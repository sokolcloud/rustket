package io.github.sokolcloud.rustket

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.io.File
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.ThreadFactory
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * A REST-only Rocket.Chat stand-in on 127.0.0.1 (a port the system picks), for the JVM tests:
 * a route table from (method, path) to a [Reply], and a log of every request. The default
 * routes answer what the add-server probe asks for (`/api/info`, the public settings, the
 * login services); any other path is a plain-text 404, the WebSocket endpoint included, so
 * a session never connects. Stop it with [close] (also after a failed test).
 */
class RestStub : AutoCloseable {
    /** A request as the stub received it. */
    data class Request(
        val method: String,
        val path: String,
        val query: String?,
        /** Lowercased names. */
        val headers: Map<String, List<String>>,
        val body: String,
    ) {
        fun header(name: String): String? = headers[name.lowercase()]?.firstOrNull()
    }

    /**
     * An answer. [hang] keeps the request open without answering until the stub closes.
     * [clientGone] makes it a download that never ends: headers, then a byte every 20 ms until
     * a write fails because the client dropped the connection, which calls [clientGone].
     */
    class Reply(
        val status: Int,
        val contentType: String,
        val body: ByteArray,
        val hang: Boolean = false,
        val clientGone: (() -> Unit)? = null,
    ) {
        companion object {
            fun json(status: Int, body: String) = Reply(status, "application/json", body.toByteArray())

            fun fixture(status: Int, name: String) = json(status, fixture(name))

            fun html(body: String) = Reply(200, "text/html", body.toByteArray())

            fun hang() = Reply(200, "text/plain", ByteArray(0), hang = true)

            fun trickle(contentType: String, clientGone: () -> Unit) =
                Reply(200, contentType, ByteArray(0), clientGone = clientGone)

            fun notFound() = Reply(404, "text/plain", "Not Found".toByteArray())
        }
    }

    private val routes = ConcurrentHashMap<String, (Request) -> Reply>()
    private val released = CountDownLatch(1)
    private val threads = AtomicInteger()
    private val executor = Executors.newCachedThreadPool(
        ThreadFactory { r ->
            Thread(r, "rest-stub-${threads.incrementAndGet()}").apply { isDaemon = true }
        },
    )
    private val server: HttpServer =
        HttpServer.create(InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0)

    /** Every request, in arrival order. */
    val requests = CopyOnWriteArrayList<Request>()

    init {
        route("GET", "/api/info", Reply.fixture(200, "info.json"))
        route("GET", "/api/v1/settings.oauth", Reply.fixture(200, "settings_oauth.json"))
        route(
            "GET",
            "/api/v1/settings.public",
            Reply.json(
                200,
                """{"settings":[{"_id":"Site_Name","value":"$SITE_NAME"},""" +
                    """{"_id":"Accounts_ShowFormLogin","value":true},""" +
                    """{"_id":"LDAP_Enable","value":false}],""" +
                    """"count":3,"offset":0,"total":3,"success":true}""",
            ),
        )
        server.createContext("/") { exchange -> serve(exchange) }
        server.executor = executor
        server.start()
    }

    /** `http://127.0.0.1:<port>`. */
    val url: String get() = "http://127.0.0.1:${server.address.port}"

    fun route(method: String, path: String, reply: Reply) {
        routes[key(method, path)] = { reply }
    }

    fun route(method: String, path: String, handler: (Request) -> Reply) {
        routes[key(method, path)] = handler
    }

    /** Answers every path, the probe's included, with [reply]: a web site, not Rocket.Chat. */
    fun answerEverything(reply: Reply) {
        routes.clear()
        routes[ANY] = { reply }
    }

    fun requestsTo(method: String, path: String): List<Request> =
        requests.filter { it.method == method && it.path == path }

    /** Waits until a request to [method] [path] arrived; fails after [timeoutMs]. */
    fun awaitRequest(method: String, path: String, timeoutMs: Long = WAIT_MS): Request {
        val deadline = System.nanoTime() + timeoutMs * 1_000_000
        while (true) {
            requestsTo(method, path).firstOrNull()?.let { return it }
            check(System.nanoTime() < deadline) { "no $method $path within $timeoutMs ms; got ${paths()}" }
            Thread.sleep(POLL_MS)
        }
    }

    fun paths(): List<String> = requests.map { "${it.method} ${it.path}" }

    private fun serve(exchange: HttpExchange) {
        try {
            val request = Request(
                method = exchange.requestMethod,
                path = exchange.requestURI.rawPath,
                query = exchange.requestURI.rawQuery,
                headers = exchange.requestHeaders.entries.associate { (k, v) -> k.lowercase() to v.toList() },
                body = exchange.requestBody.readBytes().toString(Charsets.UTF_8),
            )
            requests += request
            val handler = routes[key(request.method, request.path)] ?: routes[ANY]
            val reply = handler?.invoke(request) ?: Reply.notFound()
            val clientGone = reply.clientGone
            if (clientGone != null) {
                exchange.responseHeaders.add("Content-Type", reply.contentType)
                // Chunked, no length: the body never ends while the client reads.
                exchange.sendResponseHeaders(reply.status, 0)
                try {
                    while (!released.await(TRICKLE_MS, TimeUnit.MILLISECONDS)) {
                        exchange.responseBody.write(1)
                        exchange.responseBody.flush()
                    }
                } catch (e: IOException) {
                    clientGone()
                }
                return
            }
            if (reply.hang) {
                // Released by close(): the handler thread never outlives the stub.
                released.await()
                return
            }
            exchange.responseHeaders.add("Content-Type", reply.contentType)
            exchange.responseHeaders.add("Connection", "close")
            val length = if (reply.body.isEmpty()) -1L else reply.body.size.toLong()
            exchange.sendResponseHeaders(reply.status, length)
            if (reply.body.isNotEmpty()) exchange.responseBody.write(reply.body)
        } finally {
            exchange.close()
        }
    }

    /** Releases hanging requests, stops the server and waits for its threads. */
    override fun close() {
        released.countDown()
        server.stop(0)
        executor.shutdownNow()
        check(executor.awaitTermination(5, TimeUnit.SECONDS)) { "the stub's threads did not end" }
    }

    companion object {
        const val SITE_NAME = "Stub Chat"
        const val WAIT_MS = 10_000L
        private const val POLL_MS = 10L
        private const val TRICKLE_MS = 20L
        private const val ANY = "*"

        private fun key(method: String, path: String) = "$method $path"

        /**
         * A fixture of `crates/rocketchat/tests/fixtures/` (captured from the dev server), read
         * from the directory the Gradle test task passes as `rustket.fixturesDir`.
         */
        fun fixture(name: String): String {
            val dir = checkNotNull(System.getProperty("rustket.fixturesDir")) {
                "rustket.fixturesDir is not set (app/build.gradle.kts passes it to the test JVM)"
            }
            return File(dir, name).readText()
        }
    }
}
