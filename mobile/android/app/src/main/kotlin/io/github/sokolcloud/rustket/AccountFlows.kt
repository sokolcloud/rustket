package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountNotice
import io.github.sokolcloud.rustket.ffi.AccountObserver
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update

/**
 * An [Account]'s state and room list as [StateFlow]s and its notices as a [Flow].
 * Sets itself as the account's observer when created; [close] removes it.
 *
 * Ownership: one adapter per account, at app scope (next to the `Rustket`), shared by the
 * screens; never one per screen. [close] removes whatever observer the account has, another
 * adapter's included, and must run before `account.close()` (on a closed account it throws).
 * An adapter that is not closed stays reachable from the bindings' handle map while the
 * account lives.
 *
 * The callbacks come on the facade's thread `rustket-cb` and return at once: they only set
 * a value or offer to a buffer. Collect on a real dispatcher (Main, Default), never
 * `Dispatchers.Unconfined`: an unconfined collector would run inside the callback and hold
 * up every account and room of the `Rustket`.
 */
class AccountFlows(
    private val account: Account,
    noticeCapacity: Int = DEFAULT_NOTICE_CAPACITY,
) : AccountObserver, AutoCloseable {
    // The initial values are read before the observer is set. A delivery that claimed an
    // older snapshot before this read may reach the new observer after it (the callback
    // thread reads the observer only after claiming the value). Both snapshots carry the
    // account's revision, which grows with every publication, so a value is replaced only
    // by one with an equal (the same snapshot delivered again) or higher revision, and an
    // older snapshot can never overwrite a newer one.
    private val stateFlow = MutableStateFlow(account.state())
    private val roomListFlow = MutableStateFlow(account.roomList())

    // Kept until a collector takes them, so that a notice raised while no screen collects
    // (the user is in the browser) is not lost. Never suspends: a full buffer drops its
    // oldest notice.
    private val noticeChannel = Channel<AccountNotice>(noticeCapacity, BufferOverflow.DROP_OLDEST)

    @Volatile
    private var closed = false

    /** The latest state; starts from `account.state()`. */
    val state: StateFlow<AccountSnapshot> = stateFlow.asStateFlow()

    /** The latest room list; starts from `account.roomList()`. */
    val roomList: StateFlow<RoomListSnapshot> = roomListFlow.asStateFlow()

    /**
     * The account's notices, in order, kept until collected (beyond the capacity, 64 by
     * default, the oldest is dropped). Each notice is consumed once, by one collector: collect
     * them in one place. Ends when the adapter is closed. A notice being handed to a collector
     * at the moment that collector is cancelled is lost (as with any channel): collect in a
     * scope that lives as long as the adapter.
     */
    val notices: Flow<AccountNotice> = noticeChannel.receiveAsFlow()

    init {
        require(noticeCapacity > 0) { "noticeCapacity must be positive" }
        // setObserver delivers the current state and room list again, on the callback thread.
        account.setObserver(this)
    }

    override fun onState(state: AccountSnapshot) {
        if (closed) return
        stateFlow.update { current -> if (state.revision >= current.revision) state else current }
    }

    override fun onRoomList(list: RoomListSnapshot) {
        if (closed) return
        roomListFlow.update { current -> if (list.revision >= current.revision) list else current }
    }

    override fun onNotice(notice: AccountNotice) {
        if (closed) return
        noticeChannel.trySend(notice)
    }

    /**
     * Removes the account's observer (whichever is set, see the class comment), ignores
     * callbacks still on their way and ends [notices]. Idempotent.
     */
    override fun close() {
        if (closed) return
        closed = true
        account.setObserver(null)
        noticeChannel.close()
    }

    companion object {
        const val DEFAULT_NOTICE_CAPACITY = 64
    }
}
