package com.episodist

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

/** The PC paired with: its address and port, the key it gave this phone, its name. */
data class Pc(val host: String, val port: Int, val key: String, val name: String) {
    /** (the address that answered last, when not the one paired: away from home, a VPN's) */
    val base get() = "http://${Reach.host ?: host}:$port"
}

/** An episode: show (TVmaze id), season, episode. */
data class Key(val show: Long, val season: Int, val episode: Int) {
    fun json() = JSONArray().put(show).put(season).put(episode)
}

/** How a download goes, as the PC's downloading process tells it. */
sealed class Status {
    object Waiting : Status()
    data class Going(val done: Long, val total: Long, val rate: Long, val metadata: Boolean, val playable: List<String>, val files: List<Triple<String, Long, Long>>, val seeds: Int = 0, val peers: Int = 0, val sure: Boolean = true, val avgRate: Long = 0) : Status()
    data class Retrying(val why: String, val inSecs: Long) : Status()
    object Done : Status()
    data class Failed(val why: String) : Status()
    object Cancelled : Status()

    val running get() = this is Waiting || this is Going || this is Retrying
}

/** A download (one release: its episodes). */
data class Job(val keys: List<Key>, val show: String, val release: String, val status: Status, val paused: Boolean, val targets: List<String>, val size: Long = 0)

/** A show found on TVmaze. */
data class Show(val id: Long, val name: String, val label: String)

/** An episode of a season: its number, title, aired, had (in the library or downloading). */
/** An episode; not aired yet: when it airs (Unix seconds), if known to the second. */
data class Episode(val number: Int, val title: String, val aired: Boolean, val had: Boolean, val airsAt: Long? = null)

data class Season(val number: Int, val episodes: List<Episode>) {
    val missing get() = episodes.filter { it.aired && !it.had }
    /** None aired yet: when its first one airs (Unix seconds), if known. */
    val firstAirs get() = if (episodes.any { it.aired }) null else episodes.mapNotNull { it.airsAt }.minOrNull()
}

/** A release to choose for a season: a group in a quality (as the PC's dialog has them). */
/** A release's page at its source: its name, address, the episodes it brings, its source, size. */
data class Page(val title: String, val url: String, val episodes: List<Int> = emptyList(), val source: String = "", val size: Long = 0)

data class Option(val group: String, val quality: String, val desc: String, val count: Int, val perEpisode: Long?, val seeders: Long?, val several: Boolean, val chosen: Boolean, val same: Boolean = false, val picture: String? = null, val rest: String? = null, val pages: List<Page> = emptyList(), val seedersBy: String = "source", val knownOf: Pair<Int, Int> = 0 to 0, val said: Long? = null, val short: Pair<Int, Int>? = null, val community: String? = null, val has: List<Int> = emptyList(), val torrents: Int = 1, val halfStars: Int? = null)

/** A season's releases looked for: the episodes missing, the options; or why none. */
/** What the PC tells as it changes. */
sealed class Event {
    data class Jobs(val jobs: List<Job>) : Event()
    data class SeasonOptions(val id: Long, val season: Int, val options: Options) : Event()
    /** What a season's search does now ("searching", "checking"; null: done). */
    data class Phase(val id: Long, val season: Int, val phase: String?) : Event()
}

data class Options(val state: String, val why: String?, val missing: List<Int>, val options: List<Option>, val whyCode: String? = null, val address: String? = null)

/** A library's show missing episodes: by season, those missing, whether the season is new. */
data class Missing(val show: Show, val seasons: List<Triple<Int, List<Int>, Boolean>>)

/** What the PC is set to: a library, Prowlarr, subtitles and their languages. */
data class PcSettings(val library: Boolean, val prowlarr: Boolean, val subtitles: Boolean, val languages: List<String>)

class ApiError(message: String) : IOException(message)

object Api {
    private const val PREFS = "pc"

    fun load(context: Context): Pc? {
        Reach.init(context)
        val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val key = p.getString("key", null) ?: return null
        return Pc(p.getString("host", "") ?: "", p.getInt("port", 8471), key, p.getString("name", "") ?: "")
    }

    fun save(context: Context, pc: Pc) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("host", pc.host).putInt("port", pc.port).putString("key", pc.key).putString("name", pc.name).apply()
    }

    fun forget(context: Context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().apply()
    }

    private fun open(url: String, key: String?, method: String, body: String?, readTimeout: Int = 30_000): HttpURLConnection {
        val c = URL(url).openConnection() as HttpURLConnection
        c.requestMethod = method
        c.connectTimeout = 5_000
        c.readTimeout = readTimeout
        if (key != null) c.setRequestProperty("Authorization", "Bearer $key")
        if (body != null) {
            c.doOutput = true
            c.setRequestProperty("Content-Type", "application/json")
            c.outputStream.use { it.write(body.toByteArray()) }
        }
        return c
    }

    /** A request to the PC; its answer's text, or an ApiError with what it said. */
    /** The PC's other addresses (see Reach), asked of it and kept. */
    suspend fun learnAddresses(pc: Pc) {
        val a = runCatching { JSONObject(call(pc, "GET", "/api/addresses")).getJSONArray("addresses") }.getOrNull() ?: return
        Reach.learn((0 until a.length()).map { a.getString(it) })
    }

    /** A connection to the PC: at the address that answered last; not reached, at another it has
     * (Reach.find), kept then. */
    private fun reaching(pc: Pc, path: String, method: String, body: String?, readTimeout: Int): HttpURLConnection {
        // (a body sent connects: not reached, thrown by open itself)
        try {
            val c = open(pc.base + path, pc.key, method, body, readTimeout)
            c.connect()
            return c
        } catch (e: java.io.IOException) {
            if (!Reach.find(pc)) throw e
            return open(pc.base + path, pc.key, method, body, readTimeout)
        }
    }

    private suspend fun call(pc: Pc, method: String, path: String, body: String? = null, readTimeout: Int = 30_000): String = withContext(Dispatchers.IO) {
        val c = reaching(pc, path, method, body, readTimeout)
        try {
            val code = c.responseCode
            val text = (if (code < 400) c.inputStream else c.errorStream)?.bufferedReader()?.readText() ?: ""
            if (code >= 400) throw ApiError(runCatching { JSONObject(text).getString("error") }.getOrDefault("HTTP $code"))
            text
        } finally {
            c.disconnect()
        }
    }

    /** The PCs with Episodist on the phone's network, as they announce themselves (mDNS,
     * DNS-SD "_episodist._tcp", found by Android itself): name, address, port; the list as
     * it grows. */
    fun discover(context: Context): Flow<List<Triple<String, String, Int>>> = callbackFlow {
        val nsd = context.getSystemService(android.net.nsd.NsdManager::class.java)
        val found = java.util.concurrent.ConcurrentHashMap<String, Triple<String, String, Int>>()
        fun told(info: android.net.nsd.NsdServiceInfo) {
            val host = (if (android.os.Build.VERSION.SDK_INT >= 34) info.hostAddresses.firstOrNull { it is java.net.Inet4Address } ?: info.hostAddresses.firstOrNull() else @Suppress("DEPRECATION") info.host)
                ?.hostAddress ?: return
            val name = info.attributes["name"]?.toString(Charsets.UTF_8) ?: info.serviceName
            found[info.serviceName] = Triple(name, host, info.port)
            trySend(found.values.sortedBy { it.first.lowercase() })
        }
        fun resolve(info: android.net.nsd.NsdServiceInfo) {
            if (android.os.Build.VERSION.SDK_INT >= 34) {
                nsd.registerServiceInfoCallback(info, context.mainExecutor, object : android.net.nsd.NsdManager.ServiceInfoCallback {
                    override fun onServiceInfoCallbackRegistrationFailed(code: Int) {}
                    override fun onServiceUpdated(updated: android.net.nsd.NsdServiceInfo) = told(updated)
                    override fun onServiceLost() {}
                    override fun onServiceInfoCallbackUnregistered() {}
                })
            } else {
                @Suppress("DEPRECATION")
                nsd.resolveService(info, object : android.net.nsd.NsdManager.ResolveListener {
                    override fun onResolveFailed(i: android.net.nsd.NsdServiceInfo, code: Int) {}
                    override fun onServiceResolved(i: android.net.nsd.NsdServiceInfo) = told(i)
                })
            }
        }
        val listener = object : android.net.nsd.NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(type: String, code: Int) { close() }
            override fun onStopDiscoveryFailed(type: String, code: Int) {}
            override fun onDiscoveryStarted(type: String) { trySend(emptyList()) }
            override fun onDiscoveryStopped(type: String) {}
            override fun onServiceFound(info: android.net.nsd.NsdServiceInfo) = resolve(info)
            override fun onServiceLost(info: android.net.nsd.NsdServiceInfo) {
                found.remove(info.serviceName)
                trySend(found.values.sortedBy { it.first.lowercase() })
            }
        }
        nsd.discoverServices("_episodist._tcp", android.net.nsd.NsdManager.PROTOCOL_DNS_SD, listener)
        awaitClose { runCatching { nsd.stopServiceDiscovery(listener) } }
    }

    /** Pairs with the PC by the code it shows: its key. */
    suspend fun pair(host: String, port: Int, code: String, name: String): String = withContext(Dispatchers.IO) {
        val body = JSONObject().put("code", code.trim()).put("name", name).toString()
        val c = open("http://$host:$port/pair", null, "POST", body)
        try {
            val ok = c.responseCode < 400
            val text = (if (ok) c.inputStream else c.errorStream)?.bufferedReader()?.readText() ?: ""
            if (!ok) throw ApiError(runCatching { JSONObject(text).getString("error") }.getOrDefault("HTTP ${c.responseCode}"))
            JSONObject(text).getString("key")
        } finally {
            c.disconnect()
        }
    }

    /** What the PC tells as it changes: the downloads, or a season's options anew (its releases'
     * seeders learned). A lost connection ends it. */
    fun events(pc: Pc): Flow<Event> = callbackFlow {
        val c = reaching(pc, "/events", "GET", null, readTimeout = 60_000)
        try {
            if (c.responseCode >= 400) throw ApiError("HTTP ${c.responseCode}")
            c.inputStream.bufferedReader().use { r ->
                var name = ""
                while (isActive) {
                    val line = r.readLine() ?: break
                    when {
                        line.startsWith("event: ") -> name = line.removePrefix("event: ")
                        line.startsWith("data: ") -> {
                            val data = line.removePrefix("data: ")
                            when (name) {
                                "options" -> JSONObject(data).let { trySend(Event.SeasonOptions(it.getLong("id"), it.getInt("season"), optionsOf(it))) }
                                "phase" -> JSONObject(data).let { trySend(Event.Phase(it.getLong("id"), it.getInt("season"), if (it.isNull("phase")) null else it.getString("phase"))) }
                                else -> trySend(Event.Jobs(jobs(JSONArray(data))))
                            }
                        }
                        line.isEmpty() -> name = ""
                    }
                }
            }
        } finally {
            c.disconnect()
        }
        close()
        awaitClose { c.disconnect() }
    }.flowOn(Dispatchers.IO)

    /** An episode the PC told new (news.rs). */
    data class NewEpisode(val id: Long, val show: String, val season: Int, val episode: Int, val at: Long)

    /** When the PC last looked at the library, and the episodes it told new since `since`. */
    suspend fun news(pc: Pc, since: Long): Pair<Long, List<NewEpisode>> {
        val o = JSONObject(call(pc, "GET", "/api/news?since=$since"))
        val a = o.optJSONArray("news") ?: JSONArray()
        return o.optLong("looked") to (0 until a.length()).map { i ->
            a.getJSONObject(i).let { NewEpisode(it.getLong("id"), it.optString("show"), it.getInt("season"), it.getInt("episode"), it.getLong("at")) }
        }
    }

    suspend fun pause(pc: Pc, keys: List<Key>, on: Boolean) {
        call(pc, "POST", "/pause", JSONObject().put("keys", JSONArray(keys.map { it.json() })).put("on", on).toString())
    }

    suspend fun cancel(pc: Pc, keys: List<Key>) {
        call(pc, "POST", "/cancel", JSONObject().put("keys", JSONArray(keys.map { it.json() })).toString())
    }

    /** These episodes' seasons to go first (the line theirs first). */
    /** A download done, kept 30 days by the PC (finished.rs): its id (when, Unix ms). */
    data class Finished(val id: Long, val show: String, val keys: List<Key>, val release: String, val size: Long, val ids: List<Long> = listOf(id))

    /** The downloads done of late, the newest first. */
    suspend fun history(pc: Pc): List<Finished> {
        val a = JSONArray(call(pc, "GET", "/history"))
        return (0 until a.length()).map { i ->
            a.getJSONObject(i).let { o ->
                val k = o.optJSONArray("keys") ?: JSONArray()
                val ids = o.optJSONArray("ids")?.let { a -> (0 until a.length()).map { a.getLong(it) } } ?: listOf(o.getLong("id"))
                Finished(o.getLong("id"), o.optString("show"), (0 until k.length()).map { j -> k.getJSONArray(j).let { Key(it.getLong(0), it.getInt(1), it.getInt(2)) } }, o.optString("release"), o.optLong("size"), ids)
            }
        }
    }

    /** Taken out of the history: a season's downloads (the files stay). */
    suspend fun historyRemove(pc: Pc, ids: List<Long>) {
        call(pc, "POST", "/history/remove", JSONObject().put("ids", JSONArray(ids)).toString())
    }

    suspend fun first(pc: Pc, keys: List<Key>) {
        call(pc, "POST", "/first", JSONObject().put("keys", JSONArray(keys.map { it.json() })).toString())
    }

    suspend fun retry(pc: Pc, keys: List<Key>) {
        call(pc, "POST", "/retry", JSONObject().put("keys", JSONArray(keys.map { it.json() })).toString())
    }

    suspend fun settings(pc: Pc): PcSettings {
        val o = JSONObject(call(pc, "GET", "/api/settings"))
        val l = o.getJSONArray("languages")
        return PcSettings(o.optBoolean("library"), o.optBoolean("prowlarr"), o.optBoolean("subtitles"), (0 until l.length()).map { l.getString(it) })
    }

    suspend fun shows(pc: Pc, query: String): List<Show> {
        val a = JSONArray(call(pc, "GET", "/api/shows?q=" + URLEncoder.encode(query, "UTF-8")))
        return (0 until a.length()).map { show(a.getJSONObject(it)) }
    }

    private fun show(o: JSONObject) = Show(o.getLong("id"), o.getString("name"), o.getString("label"))

    suspend fun seasons(pc: Pc, id: Long): Pair<Show, List<Season>> {
        val o = JSONObject(call(pc, "GET", "/api/show?id=$id"))
        val s = o.getJSONArray("seasons")
        return show(o.getJSONObject("show")) to (0 until s.length()).map { i ->
            val so = s.getJSONObject(i)
            val e = so.getJSONArray("episodes")
            Season(so.getInt("season"), (0 until e.length()).map { j ->
                val eo = e.getJSONObject(j)
                Episode(eo.getInt("episode"), eo.optString("title"), eo.optBoolean("aired"), eo.optBoolean("had"), if (eo.isNull("airs_at") || !eo.has("airs_at")) null else eo.getLong("airs_at"))
            })
        }
    }

    /** A season's releases (searched on the PC through Prowlarr: may take a while). */
    suspend fun options(pc: Pc, id: Long, season: Int): Options =
        optionsOf(JSONObject(call(pc, "GET", "/api/options?id=$id&season=$season", readTimeout = 180_000)))

    /** A season's options as the PC tells them. */
    fun optionsOf(o: JSONObject): Options {
        val m = o.optJSONArray("missing") ?: JSONArray()
        val a = o.optJSONArray("options") ?: JSONArray()
        return Options(
            o.getString("state"),
            o.optString("why").ifEmpty { null },
            (0 until m.length()).map { m.getJSONObject(it).getInt("episode") },
            (0 until a.length()).map { i ->
                val x = a.getJSONObject(i)
                Option(x.getString("group"), x.getString("quality"), x.optString("desc"), x.optInt("count"),
                    if (x.isNull("per_episode")) null else x.getLong("per_episode"),
                    if (x.isNull("seeders")) null else x.getLong("seeders"),
                    x.optBoolean("several"), x.optBoolean("chosen"), x.optBoolean("same"), x.optString("picture").takeIf { it.isNotEmpty() && it != "null" }, x.optString("rest").takeIf { it.isNotEmpty() && it != "null" },
                    x.optJSONArray("pages")?.let { p ->
                        (0 until p.length()).map { k ->
                            p.getJSONObject(k).let { Page(it.getString("title"), it.getString("url"), it.optJSONArray("episodes")?.let { e -> (0 until e.length()).map { e.getInt(it) } } ?: emptyList(), it.optString("source"), it.optLong("size")) }
                        }
                    } ?: emptyList(),
                    x.optString("seeders_by", "source"),
                    x.optJSONArray("known_of")?.let { it.optInt(0) to it.optInt(1) } ?: (0 to 0),
                    if (x.isNull("said")) null else x.optLong("said"),
                    x.optJSONArray("short")?.let { it.optInt(0) to it.optInt(1) },
                    x.optString("community").takeIf { it.isNotEmpty() && it != "null" },
                    x.optJSONArray("has")?.let { h -> (0 until h.length()).map { h.getInt(it) } } ?: emptyList(),
                    x.optInt("torrents", 1),
                    if (x.isNull("half_stars")) null else x.optInt("half_stars"))
            },
            whyCode = o.optString("why_code").ifEmpty { null },
            address = o.optString("address").ifEmpty { null },
        )
    }

    /** Downloads the chosen seasons (each its option); how many episodes. */
    suspend fun download(pc: Pc, id: Long, seasons: List<Pair<Int, Option>>, subtitles: List<String>): Int {
        val body = JSONObject()
            .put("id", id)
            .put("seasons", JSONArray(seasons.map { (s, o) -> JSONObject().put("season", s).put("group", o.group).put("quality", o.quality) }))
            .put("subtitles", JSONArray(subtitles))
        return JSONObject(call(pc, "POST", "/api/download", body.toString(), readTimeout = 180_000)).optInt("episodes")
    }

    /** An option chosen by hand: the PC asks who shares all its releases (told by the events). */
    suspend fun picked(pc: Pc, id: Long, season: Int, o: Option) {
        val body = JSONObject().put("id", id).put("season", season).put("group", o.group).put("quality", o.quality)
        call(pc, "POST", "/api/picked", body.toString())
    }

    /** The library's shows missing aired episodes; whether the PC is still looking. */
    suspend fun missing(pc: Pc, refresh: Boolean): Pair<Boolean, List<Missing>> {
        val o = JSONObject(call(pc, "GET", "/api/missing" + if (refresh) "?refresh=1" else ""))
        val a = o.getJSONArray("shows")
        return o.optBoolean("looking") to (0 until a.length()).map { i ->
            val x = a.getJSONObject(i)
            val m = x.getJSONArray("missing")
            Missing(show(x.getJSONObject("show")), (0 until m.length()).map { j ->
                val s = m.getJSONObject(j)
                val e = s.getJSONArray("episodes")
                Triple(s.getInt("season"), (0 until e.length()).map { e.getInt(it) }, s.optBoolean("new"))
            })
        }
    }

    private fun jobs(a: JSONArray): List<Job> = (0 until a.length()).map { i ->
        val o = a.getJSONObject(i)
        val k = o.getJSONArray("keys")
        val keys = (0 until k.length()).map { j -> k.getJSONArray(j).let { Key(it.getLong(0), it.getInt(1), it.getInt(2)) } }
        val t = o.optJSONArray("targets") ?: JSONArray()
        Job(keys, o.optString("show"), o.optString("release"), status(o.get("status")), o.optBoolean("paused"), (0 until t.length()).map { t.getString(it) }, o.optLong("size"))
    }

    private fun status(s: Any): Status = when (s) {
        "Waiting" -> Status.Waiting
        "Done" -> Status.Done
        "Cancelled" -> Status.Cancelled
        is JSONObject -> when {
            s.has("Going") -> s.getJSONObject("Going").let { g ->
                val p = g.optJSONArray("playable") ?: JSONArray()
                val f = g.optJSONArray("files") ?: JSONArray()
                Status.Going(
                    g.optLong("done"), g.optLong("total"), g.optLong("rate"), g.optBoolean("metadata"),
                    (0 until p.length()).map { p.getString(it) },
                    (0 until f.length()).map { j -> f.getJSONArray(j).let { Triple(it.getString(0), it.getLong(1), it.getLong(2)) } },
                    g.optInt("seeds"), g.optInt("peers"), g.optBoolean("sure", true), g.optLong("avg_rate"),
                )
            }
            s.has("Failed") -> Status.Failed(s.getString("Failed"))
            s.has("Retrying") -> s.getJSONObject("Retrying").let { Status.Retrying(it.optString("why"), it.optLong("in_secs")) }
            else -> Status.Waiting
        }
        else -> Status.Waiting
    }
}

/** The PC's addresses besides the one paired (its home network's): a VPN's as Tailscale's (100.x),
 * asked of it (GET /api/addresses) and kept. A request not reaching the PC tries each (a short
 * look: its port answers); the one that does is used then, the paired one tried first again as the
 * app starts. */
object Reach {
    @Volatile var host: String? = null
    private var prefs: android.content.SharedPreferences? = null

    fun init(context: Context) {
        if (prefs == null) prefs = context.getSharedPreferences("reach", Context.MODE_PRIVATE)
    }

    private fun known(): List<String> = prefs?.getString("addresses", "")?.split(',')?.filter { it.isNotBlank() } ?: emptyList()

    fun learn(addresses: List<String>) {
        // (a VPN's first: it reaches the PC from anywhere)
        val sorted = addresses.sortedBy { if (it.startsWith("100.")) 0 else 1 }
        prefs?.edit()?.putString("addresses", sorted.joinToString(","))?.apply()
    }

    /** Another address answering (the PC's port open there, 2 s): used from now. */
    fun find(pc: Pc): Boolean {
        val tried = host ?: pc.host
        for (a in listOf(pc.host) + known()) {
            if (a == tried) continue
            val ok = runCatching { java.net.Socket().use { it.connect(java.net.InetSocketAddress(a, pc.port), 2_000) } }.isSuccess
            if (ok) {
                host = a.takeIf { it != pc.host }
                return true
            }
        }
        return false
    }
}
