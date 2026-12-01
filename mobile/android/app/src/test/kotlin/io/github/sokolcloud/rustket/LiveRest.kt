package io.github.sokolcloud.rustket

import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration
import java.util.UUID

/**
 * Plain REST calls to the live dev server for the opt-in tests (JDK `HttpClient`, no proxy:
 * the server runs on this machine). Tokens stay inside: never printed, never in a message.
 * The JSON is read with small patterns, since the test classpath has no JSON library that
 * works off the device (`org.json` is a stub there).
 */
class LiveRest(private val base: String) {
    /** A REST login; [logout] it when done (only this token, never everywhere). */
    class Login internal constructor(val userId: String, internal val token: String)

    private val http: HttpClient = HttpClient.newBuilder()
        .proxy(HttpClient.Builder.NO_PROXY)
        // HTTP/1.1: the default asks to upgrade to h2c, which the server leaves unanswered.
        .version(HttpClient.Version.HTTP_1_1)
        .connectTimeout(Duration.ofSeconds(10))
        .build()

    fun login(user: String, password: String): Login {
        val body = post(null, "/api/v1/login", """{"user":${quote(user)},"password":${quote(password)}}""")
        return Login(field(body, "userId"), field(body, "authToken"))
    }

    fun logout(login: Login) {
        post(login, "/api/v1/logout", "{}")
    }

    /** Creates a private group named [name] with [members]; returns its id. */
    fun createGroup(login: Login, name: String, members: List<String>): String {
        val list = members.joinToString(",", "[", "]") { quote(it) }
        val body = post(login, "/api/v1/groups.create", """{"name":${quote(name)},"members":$list}""")
        val group = Regex(""""group"\s*:\s*\{.*?"_id"\s*:\s*"([^"]+)"""", RegexOption.DOT_MATCHES_ALL)
            .find(body) ?: error("groups.create: no group id in the answer")
        return group.groupValues[1]
    }

    fun deleteGroup(login: Login, roomId: String) {
        post(login, "/api/v1/groups.delete", """{"roomId":${quote(roomId)}}""")
    }

    /** Sends [text] to [roomId] under a message id made here (chat.sendMessage); returns it. */
    fun postMessage(login: Login, roomId: String, text: String): String {
        val id = UUID.randomUUID().toString().replace("-", "").take(17)
        post(
            login,
            "/api/v1/chat.sendMessage",
            """{"message":{"_id":${quote(id)},"rid":${quote(roomId)},"msg":${quote(text)}}}""",
        )
        return id
    }

    private fun post(login: Login?, path: String, json: String): String {
        val request = HttpRequest.newBuilder(URI.create(base.trimEnd('/') + path))
            .timeout(Duration.ofSeconds(30))
            .header("Content-Type", "application/json")
            .apply {
                if (login != null) {
                    header("X-User-Id", login.userId)
                    header("X-Auth-Token", login.token)
                }
            }
            .POST(HttpRequest.BodyPublishers.ofString(json))
            .build()
        val response = http.send(request, HttpResponse.BodyHandlers.ofString())
        // The body of a failed call is shown: none of these calls echoes a token on failure.
        check(response.statusCode() == 200) { "POST $path: HTTP ${response.statusCode()} ${response.body().take(300)}" }
        return response.body()
    }

    private fun field(body: String, name: String): String =
        Regex(""""$name"\s*:\s*"([^"]+)"""").find(body)?.groupValues?.get(1)
            ?: error("no $name in the answer")

    companion object {
        fun quote(s: String): String = buildString {
            append('"')
            for (c in s) {
                when {
                    c == '"' -> append("\\\"")
                    c == '\\' -> append("\\\\")
                    c < ' ' -> append("\\u%04x".format(c.code))
                    else -> append(c)
                }
            }
            append('"')
        }
    }
}
