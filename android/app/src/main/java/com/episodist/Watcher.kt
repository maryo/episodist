package com.episodist

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job as Task
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch

/** The downloads on the PC as they change (one connection for the app and its notifications):
 * connected again when lost; what is worth telling (an episode playable, downloaded, failed)
 * told as a notification. */
object Watcher {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val state = MutableStateFlow<List<Job>>(emptyList())
    /** A season's options told anew (its releases' seeders learned on the PC). */
    val seasonOptions = kotlinx.coroutines.flow.MutableSharedFlow<Event.SeasonOptions>(extraBufferCapacity = 16)
    /** What the seasons' searches do now (show id, season → "searching", "checking"). */
    val phases = MutableStateFlow<Map<Pair<Long, Int>, String>>(emptyMap())
    /** Whether the PC answers (false: it did not, the last time). */
    val reachable = MutableStateFlow(true)
    private var watching: Pc? = null
    private var task: Task? = null
    private var seen: Map<Key, Status>? = null
    private val playableSeen = mutableSetOf<String>()

    fun jobs(context: Context, pc: Pc): StateFlow<List<Job>> {
        if (watching != pc) {
            task?.cancel()
            watching = pc
            seen = null
            val app = context.applicationContext
            task = scope.launch {
                // (a connection dropped while the app was away is tried again at once: not
                // answering said only when that fails too)
                var fails = 0
                while (true) {
                    try {
                        Api.events(pc).collect { e ->
                            fails = 0
                            reachable.value = true
                            when (e) {
                                is Event.Jobs -> {
                                    state.value = e.jobs
                                    tell(app, e.jobs)
                                }
                                is Event.SeasonOptions -> seasonOptions.tryEmit(e)
                                is Event.Phase -> phases.value = if (e.phase == null) phases.value - (e.id to e.season) else phases.value + ((e.id to e.season) to e.phase)
                            }
                        }
                    } catch (e: Exception) {
                        fails++
                        if (fails >= 2) reachable.value = false
                    }
                    delay(if (fails <= 1) 300 else 3_000)
                }
            }
        }
        return state
    }

    /** Notifications: an episode that can be played, a download done or failed (changes only,
     * not what was so when the app started); the service kept while some go. */
    private fun tell(context: Context, jobs: List<Job>) {
        val now = jobs.flatMap { j -> j.keys.map { it to j.status } }.toMap()
        val before = seen
        seen = now
        val first = before == null
        for (j in jobs) {
            val name = { i: Int -> j.targets.getOrNull(i)?.substringAfterLast('\\')?.substringAfterLast('/') ?: j.show }
            val s = j.status
            if (s is Status.Going) {
                for (p in s.playable) {
                    if (playableSeen.add(p) && !first) notify(context, p.hashCode(), context.getString(R.string.note_playable, "${j.show} – ${p.substringAfterLast('\\').substringAfterLast('/').substringBeforeLast('.')}"))
                }
            }
            if (first) continue
            val was = before?.get(j.keys.first())
            if (s is Status.Done && was != null && was !is Status.Done) notify(context, j.release.hashCode(), context.getString(R.string.note_done, if (j.keys.size == 1) "${j.show} – ${name(0)}" else j.show))
            if (s is Status.Failed && was != null && was !is Status.Failed) notify(context, j.release.hashCode(), context.getString(R.string.note_failed, j.show))
        }
        // (downloads going: the process kept alive, to tell them)
        if (jobs.any { it.status.running }) WatchService.start(context) else WatchService.stop(context)
    }

    private fun channel(context: Context, id: String, name: Int, importance: Int) {
        if (Build.VERSION.SDK_INT >= 26) {
            context.getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel(id, context.getString(name), importance))
        }
    }

    private fun opening(context: Context) = PendingIntent.getActivity(context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)

    private fun notify(context: Context, id: Int, text: String) {
        channel(context, "downloads", R.string.channel_downloads, NotificationManager.IMPORTANCE_DEFAULT)
        val n = Notification.Builder(context, "downloads")
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle("Episodist")
            .setContentText(text)
            .setContentIntent(opening(context))
            .setAutoCancel(true)
            .build()
        runCatching { context.getSystemService(NotificationManager::class.java).notify(id, n) }
    }

    internal fun watchingNotification(context: Context): Notification {
        channel(context, "watching", R.string.channel_watching, NotificationManager.IMPORTANCE_MIN)
        return Notification.Builder(context, "watching")
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(context.getString(R.string.watching))
            .setContentIntent(opening(context))
            .setOngoing(true)
            .build()
    }
}

/** Keeps the app running while downloads go on the PC (their notifications come). */
class WatchService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val n = Watcher.watchingNotification(this)
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else startForeground(1, n)
        return START_NOT_STICKY
    }

    companion object {
        @Volatile private var on = false

        fun start(context: Context) {
            if (on) return
            on = true
            runCatching { context.startForegroundService(Intent(context, WatchService::class.java)) }.onFailure { on = false }
        }

        fun stop(context: Context) {
            if (!on) return
            on = false
            context.stopService(Intent(context, WatchService::class.java))
        }
    }
}
