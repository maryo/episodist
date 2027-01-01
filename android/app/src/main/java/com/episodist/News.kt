package com.episodist

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit

/** The library's new episodes: the PC looks at 4:00 UTC (news.rs); the phone asks from 4:30 UTC,
 * once a day (asked each hour till then, nothing sent till it is time: a time checked only),
 * again later that day when the PC had not looked yet (it was off). Told quietly: no sound, nobody
 * woken. Off: in Android's settings of the channel "New episodes". */
object News {
    /** The episodes told new not looked at yet ("id/season/episode"): a badge on the Missing tab,
     * "nové" in its list; gone once the tab was looked at (left). */
    val unseen = kotlinx.coroutines.flow.MutableStateFlow<Set<String>>(emptySet())

    fun load(context: Context) {
        unseen.value = context.getSharedPreferences("news", Context.MODE_PRIVATE).getStringSet("unseen", emptySet())?.toSet() ?: emptySet()
    }

    fun add(context: Context, keys: Collection<String>) {
        val all = unseen.value + keys
        context.getSharedPreferences("news", Context.MODE_PRIVATE).edit().putStringSet("unseen", all).apply()
        unseen.value = all
    }

    fun seen(context: Context) {
        if (unseen.value.isEmpty()) return
        context.getSharedPreferences("news", Context.MODE_PRIVATE).edit().remove("unseen").apply()
        unseen.value = emptySet()
    }

    fun key(show: Long, season: Int, episode: Int) = "$show/$season/$episode"

    fun schedule(context: Context) {
        val work = PeriodicWorkRequestBuilder<NewsWorker>(1, TimeUnit.HOURS)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
            .build()
        WorkManager.getInstance(context).enqueueUniquePeriodicWork("news", ExistingPeriodicWorkPolicy.KEEP, work)
        // (and once now, as the app opens: the same rules, asked no later than that)
        WorkManager.getInstance(context).enqueueUniqueWork(
            "news-now", androidx.work.ExistingWorkPolicy.REPLACE,
            androidx.work.OneTimeWorkRequestBuilder<NewsWorker>().setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()).build(),
        )
    }
}

class NewsWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val p = applicationContext.getSharedPreferences("news", Context.MODE_PRIVATE)
        val now = System.currentTimeMillis() / 1000
        val day = now / 86_400
        // (today's asked already, or not 4:30 UTC yet: nothing asked)
        if (p.getLong("asked_day", -1) == day || now % 86_400 < 4 * 3600 + 30 * 60) return Result.success()
        val pc = Api.load(applicationContext) ?: return Result.success()
        val since = p.getLong("since", 0)
        val (looked, news) = runCatching { Api.news(pc, since) }.getOrElse { return Result.success() }
        // (the PC not looked today yet, off at 4:00: asked again in an hour)
        val todayLooked = looked >= day * 86_400 + 4 * 3600
        val newest = news.maxOfOrNull { it.at } ?: since
        // (the first time: what was told before, not told again)
        if (since > 0 && news.isNotEmpty()) tell(news)
        p.edit().putLong("since", maxOf(newest, if (since == 0L) looked else since)).apply {
            if (todayLooked) putLong("asked_day", day)
        }.apply()
        return Result.success()
    }

    private fun tell(news: List<Api.NewEpisode>) {
        val context = applicationContext
        News.add(context, news.map { News.key(it.id, it.season, it.episode) })
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel("news", context.getString(R.string.channel_news), NotificationManager.IMPORTANCE_LOW))
        // a line a show: "Silo 2×05, 2×06"
        val lines = news.groupBy { it.id }.values.map { eps -> eps.first().show + " " + eps.joinToString(", ") { "${it.season}×%02d".format(it.episode) } }
        val open = PendingIntent.getActivity(
            context, 2,
            Intent(context, MainActivity::class.java).putExtra("tab", 2).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = Notification.Builder(context, "news")
            .setSmallIcon(android.R.drawable.stat_notify_more)
            .setContentTitle(context.getString(R.string.note_news))
            .setContentText(lines.joinToString("; "))
            .setStyle(Notification.BigTextStyle().bigText(lines.joinToString("\n")))
            .setContentIntent(open)
            // (how many not looked at yet: a number on the launcher's icon, where it shows one)
            .setNumber(News.unseen.value.size)
            .setAutoCancel(true)
            .build()
        runCatching { manager.notify(7001, n) }
    }
}
