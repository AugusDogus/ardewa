package com.ardia.browser

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

internal class PageScriptlets(
    private val register: (String) -> (() -> Unit)?,
    private val post: (Runnable) -> Unit,
    private val policyFor: (String) -> String?,
    private val waitMillis: Long = WAIT_MILLIS,
) {
    enum class BeforeRequest { CURRENT, INSTALLED, LATE }

    private var remove: (() -> Unit)? = null
    private var url: String? = null

    @Volatile
    private var installed: String? = null

    @Volatile
    private var generation = 0L

    val isInstalled: Boolean get() = installed != null

    fun navigate(url: String) {
        generation++
        show(url)
    }

    fun pageStarted(url: String) {
        generation++
        show(url)
    }

    private fun show(url: String) {
        this.url = url
        install(policyFor(url))
    }

    fun refresh() {
        url?.let { install(policyFor(it)) }
    }

    private fun install(script: String?) {
        if (script == installed) return
        remove?.invoke()
        remove = null
        installed = null
        if (script == null) return
        remove = register(script) ?: return
        installed = script
    }

    fun beforeRequest(url: String, isCurrent: () -> Boolean): BeforeRequest {
        val asked = generation
        val current = policyFor(url) == installed
        val done = CountDownLatch(1)
        post(Runnable {
            try {
                if (asked == generation && isCurrent()) show(url)
            } finally {
                done.countDown()
            }
        })
        if (current) return BeforeRequest.CURRENT
        return if (done.await(waitMillis, TimeUnit.MILLISECONDS)) BeforeRequest.INSTALLED else BeforeRequest.LATE
    }

    fun forget() {
        remove = null
        url = null
        installed = null
        generation++
    }

    private companion object {
        const val WAIT_MILLIS = 500L
    }
}
