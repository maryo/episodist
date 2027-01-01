package com.episodist

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.outlined.PlayCircle
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** A season's downloads (as the PC's bars have them): its jobs. */
/// The width of the percentages' column ("100 %").
private val PERCENT = 40.dp

/// A release's group, as its name ends ("…H 264-playWEB" → playWEB).
private fun groupOf(release: String): String = release.substringAfterLast('-').substringBefore(' ').substringBefore('[').trim()

/// A torrent's seeds and peers now: "3 seedy, 5 peerů".
@Composable
private fun swarm(s: Status.Going): String =
    pluralStringResource(R.plurals.seeders_n, s.seeds, s.seeds) + ", " + pluralStringResource(R.plurals.peers_n, s.peers, s.peers)

private data class Group(val show: String, val showId: Long, val season: Int, val jobs: List<Job>) {
    val keys get() = jobs.flatMap { it.keys.filter { k -> k.season == season } }
}

@Composable
fun DownloadsScreen(pc: Pc, jobs: List<Job>, open: (Show) -> Unit = {}) {
    val reachable by Watcher.reachable.collectAsState()
    // running or failed, by show and season (done ones a while, as the PC keeps them), in the
    // PC's order: who goes first (set by "download first", here or in the PC's window)
    val groups = jobs
        .flatMap { j -> j.keys.map { it.season }.distinct().map { s -> Triple(j.keys.first().show, s, j) } }
        .groupBy { it.first to it.second }
        .map { (k, v) -> Group(v.first().third.show, k.first, k.second, v.map { it.third }.distinct()) }
    // the downloads done of late (the PC keeps 30 days): asked again as one is done
    val scope = rememberCoroutineScope()
    var history by remember(pc) { mutableStateOf<List<Api.Finished>>(emptyList()) }
    val doneCount = jobs.count { it.status is Status.Done }
    LaunchedEffect(pc, doneCount) { runCatching { Api.history(pc) }.onSuccess { history = it } }
    Column(Modifier.fillMaxSize()) {
        if (!reachable) {
            Text(stringResource(R.string.unreachable), color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
        }
        if (groups.isEmpty() && history.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(stringResource(R.string.nothing_downloading), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        } else {
            LazyColumn(contentPadding = PaddingValues(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (groups.isEmpty()) item {
                    Text(stringResource(R.string.nothing_downloading), Modifier.padding(horizontal = 4.dp, vertical = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                items(groups, key = { "${it.showId}/${it.season}" }) { GroupCard(pc, it) }
                // (the section as the app's others, the cards' margin taken back: as wide as them)
                if (history.isNotEmpty()) item {
                    Column(Modifier.layout { m, c ->
                        val p = m.measure(c.copy(maxWidth = c.maxWidth + 24.dp.roundToPx(), minWidth = 0))
                        layout(c.maxWidth, p.height) { p.place(-12.dp.roundToPx(), 0) }
                    }) {
                        Group(stringResource(R.string.downloaded_history)) {
                            for (d in history) row { FinishedRow(d, { d.keys.firstOrNull()?.let { open(Show(it.show, d.show, d.show)) } }) { scope.launch { runCatching { Api.historyRemove(pc, d.ids) }; history = history.filter { it.id != d.id } } } }
                        }
                    }
                }
            }
        }
    }
}

/** One season downloaded: the show, what it brought, how big, when; tapped: the show opened (what
 * it was, recommended and forgotten); held: taken out (the files stay). */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FinishedRow(d: Api.Finished, open: () -> Unit, remove: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val seasons = d.keys.map { it.season }.distinct()
    val eps = d.keys.map { it.episode }.sorted()
    val what = when {
        seasons.size == 1 && eps.size == 1 -> "${seasons[0]}×%02d".format(eps[0])
        seasons.size == 1 -> stringResource(R.string.season_n, seasons[0]) + ", " + stringResource(R.string.episodes_range, eps.first(), eps.last())
        else -> d.keys.joinToString(", ") { "${it.season}×%02d".format(it.episode) }
    }
    Box {
        ListItem(
            headlineContent = { Text(d.show, maxLines = 1, overflow = TextOverflow.Ellipsis) },
            supportingContent = { Text("$what, ${size(d.size)}, ${whenDone(d.id)}", maxLines = 1, overflow = TextOverflow.Ellipsis) },
            colors = rowColors(),
            modifier = Modifier.combinedClickable(onClick = open, onLongClick = { menu = true }),
        )
        DropdownMenu(menu, { menu = false }) {
            DropdownMenuItem({ Text(stringResource(R.string.history_remove)) }, { menu = false; remove() })
        }
    }
}

/** When a download was done, in the phone's time: "dnes 14:02", "včera 9:15", "28. 12.". */
@Composable
private fun whenDone(ms: Long): String {
    val zone = java.time.ZoneId.systemDefault()
    val t = java.time.Instant.ofEpochMilli(ms).atZone(zone)
    val days = java.time.temporal.ChronoUnit.DAYS.between(t.toLocalDate(), java.time.LocalDate.now(zone)).toInt()
    val clock = t.toLocalTime().format(java.time.format.DateTimeFormatter.ofPattern("H:mm"))
    return when (days) {
        0 -> stringResource(R.string.done_today, clock)
        1 -> stringResource(R.string.done_yesterday, clock)
        else -> "${t.dayOfMonth}. ${t.monthValue}."
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun GroupCard(pc: Pc, g: Group) {
    val scope = rememberCoroutineScope()
    var open by remember { mutableStateOf(false) }
    // held: a menu (to download it first)
    var menu by remember { mutableStateOf(false) }
    var cancelling by remember { mutableStateOf(false) }
    val statuses = g.jobs.map { it.status }
    val going = statuses.filterIsInstance<Status.Going>()
    val failed = statuses.filterIsInstance<Status.Failed>().firstOrNull()
    val paused = g.jobs.filter { it.status.running }.let { r -> r.isNotEmpty() && r.all { it.paused } }
    val running = statuses.any { it.running }
    // (the ones done count too: the season's progress, not only of what goes)
    val doneSize = g.jobs.filter { it.status is Status.Done }.sumOf { it.size }
    val done = going.sumOf { it.done } + doneSize
    val total = going.sumOf { it.total } + doneSize
    val rateNow = going.sumOf { it.rate }
    // (the time left by the speed on average, as qBittorrent: not jumping with it)
    val rateAvg = going.sumOf { if (it.avgRate > 0) it.avgRate else it.rate }
    val line = when {
        failed != null -> stringResource(R.string.failed, failed.why)
        // (paused: how much is there still said, the speed not; that it is paused said by its ▶
        // and the bar grey)
        paused && going.isNotEmpty() && total > 0 -> "${size(done)}/${size(total)}"
        paused -> stringResource(R.string.paused)
        going.isNotEmpty() && going.all { it.metadata } -> stringResource(R.string.reading)
        going.isNotEmpty() -> "${size(done)}/${size(total)}" + (if (g.jobs.size == 1) ", " + swarm(going[0]) else "")
        statuses.all { it is Status.Done } -> stringResource(R.string.done)
        statuses.all { it is Status.Cancelled } -> stringResource(R.string.cancelled)
        else -> statuses.filterIsInstance<Status.Retrying>().firstOrNull()?.let { stringResource(R.string.retrying, it.inSecs.toInt(), it.why) } ?: stringResource(R.string.waiting)
    }
    // (a tile as the other lists have; failed: in the error colour)
    val tile = if (failed != null) MaterialTheme.colorScheme.errorContainer else MaterialTheme.colorScheme.surfaceContainerHigh
    Surface(
        shape = androidx.compose.foundation.shape.RoundedCornerShape(24.dp),
        color = tile,
        modifier = Modifier.fillMaxWidth().animateContentSize().clip(androidx.compose.foundation.shape.RoundedCornerShape(24.dp))
            .combinedClickable(onClick = { open = !open }, onLongClick = { if (running) menu = true }),
    ) {
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.download_first)) },
                onClick = {
                    menu = false
                    scope.launch { runCatching { Api.first(pc, g.keys) } }
                },
            )
        }
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    // the show as the lists' names are; what goes on under it, grey
                    // (which episodes beside it, grey: a long name wraps)
                    val which = stringResource(R.string.season_n, g.season) + ", " +
                        (if (g.keys.size == 1) stringResource(R.string.episode_n, g.keys[0].episode).lowercase() else pluralStringResource(R.plurals.n_episodes, g.keys.size, g.keys.size))
                    val grey = MaterialTheme.colorScheme.onSurfaceVariant
                    val small = MaterialTheme.typography.bodyMedium.fontSize
                    Text(
                        androidx.compose.ui.text.buildAnnotatedString {
                            append(g.show)
                            append("  ")
                            withStyle(androidx.compose.ui.text.SpanStyle(color = grey, fontSize = small)) { append(which) }
                        },
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    // how it goes, one line
                    Text(line, style = MaterialTheme.typography.bodyMedium, color = grey)
                }
                if (running) {
                    // (paused: ▶ filled in the app's colour, what says it is paused and goes on)
                    if (paused) FilledIconButton({ scope.launch { runCatching { Api.pause(pc, g.keys, false) } } }) {
                        Icon(Icons.Filled.PlayArrow, stringResource(R.string.resume))
                    } else IconButton({ scope.launch { runCatching { Api.pause(pc, g.keys, true) } } }) {
                        Icon(Icons.Filled.Pause, stringResource(R.string.pause), tint = MaterialTheme.colorScheme.onSurface)
                    }
                }
                if (running || failed != null) {
                    IconButton({ cancelling = true }) { Icon(Icons.Filled.Delete, stringResource(R.string.cancel_download), tint = MaterialTheme.colorScheme.onSurface) }
                }
            }
            // what is downloaded (the release; several: their group, how many torrents), and how
            // far, in the column of the episodes' percentages below
            val releases = g.jobs.map { it.release }.distinct()
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    if (releases.size == 1) releases[0]
                    else releases.map { groupOf(it) }.distinct().let { gs ->
                        (if (gs.size == 1) gs[0] + ", " else "") + pluralStringResource(R.plurals.n_torrents, releases.size, releases.size)
                    },
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                // (its speed beside its percentage, while it goes)
                // (and the time left at it: "3,0 MB/s, 12 min")
                if (going.isNotEmpty() && !paused && going.any { !it.metadata }) Text(rate(rateNow) + (if (rateAvg > 0 && total > done) ", " + left((total - done) / rateAvg) else ""), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                // (folded: whether its first episode plays, the icon alone; unfolded, each episode
                // says it. Paused, or not known yet to play on (after going on, till measured):
                // grey, what is there plays)
                val firstOne = g.jobs.flatMap { j -> j.keys.mapIndexedNotNull { i, k -> if (k.season == g.season) Triple(k.episode, j, j.targets.getOrNull(i) ?: "") else null } }.minByOrNull { it.first }
                val firstPlays = firstOne?.let { (_, j, t) -> j.status is Status.Done || (j.status as? Status.Going)?.playable?.any { t.isNotEmpty() && it.startsWith(t) } == true } == true
                val firstSure = firstOne?.let { (_, j, _) -> j.status is Status.Done || (!j.paused && (j.status as? Status.Going)?.sure != false) } == true
                // (the ▶ where the episodes' are, right beside the percentage)
                if (going.isNotEmpty() && total > 0) PlayPercent(!open && firstPlays, firstSure, "${done * 100 / total} %")
            }
            // (paused: the bar grey)
            if (going.isNotEmpty() && total > 0) LinearProgressIndicator(
                { (done.toFloat() / total).coerceIn(0f, 1f) },
                Modifier.fillMaxWidth(),
                color = if (paused) MaterialTheme.colorScheme.outline else ProgressIndicatorDefaults.linearColor,
            )
            else if (running && !paused) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (failed != null) {
                TextButton({ scope.launch { runCatching { Api.retry(pc, g.keys) } } }) { Text(stringResource(R.string.try_again)) }
            }
            // each episode: its name, how far, playable
            if (open) {
                for (j in g.jobs) {
                    val s = j.status as? Status.Going
                    j.keys.forEachIndexed { i, k ->
                        if (k.season != g.season) return@forEachIndexed
                        val target = j.targets.getOrNull(i) ?: ""
                        val name = target.substringAfterLast('\\').substringAfterLast('/').ifEmpty { stringResource(R.string.episode_n, k.episode) }
                        val file = s?.files?.firstOrNull { it.first.startsWith(target) && target.isNotEmpty() }
                        // (done: plays, whole)
                        val playable = j.status is Status.Done || s?.playable?.any { it.startsWith(target) && target.isNotEmpty() } == true
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Column(Modifier.weight(1f)) {
                                Text(name, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                // several torrents: each one's seeds and peers under its first episode
                                // (one torrent: said once, above)
                                // several torrents, under each one's first episode: its group when the
                                // groups differ (one group: said above), its seeds, peers and speed while it goes
                                val group = if (g.jobs.map { groupOf(it.release) }.distinct().size > 1) groupOf(j.release) else null
                                val people = if (s != null && !j.paused) swarm(s) + (if (!s.metadata) ", " + rate(s.rate) else "") else null
                                if (g.jobs.size > 1 && i == 0 && (group != null || people != null)) Text(
                                    listOfNotNull(group, people).joinToString(", "),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            val percent = when {
                                j.status is Status.Done -> "100 %"
                                file != null && file.third > 0 -> "${file.second * 100 / file.third} %"
                                else -> ""
                            }
                            PlayPercent(playable, j.status is Status.Done || (!j.paused && s?.sure != false), percent)
                        }
                    }
                }
            }
        }
    }
    if (cancelling) {
        AlertDialog(
            onDismissRequest = { cancelling = false },
            title = { Text(stringResource(R.string.cancel_download)) },
            text = { Text(stringResource(R.string.cancel_download_text)) },
            confirmButton = { TextButton({ cancelling = false; scope.launch { runCatching { Api.cancel(pc, g.keys) } } }) { Text(stringResource(R.string.cancel_download)) } },
            dismissButton = { TextButton({ cancelling = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** The time left, short: "1 h 5 min", "12 min", "40 s". */
fun left(secs: Long): String = when {
    secs >= 3600 -> "${secs / 3600} h ${secs % 3600 / 60} min"
    secs >= 60 -> "${secs / 60} min"
    else -> "$secs s"
}

/** A percentage with the ▶ right before it when the episode plays (grey: paused, or not known yet
 * to play on), its place kept when not: the same column folded and unfolded. */
@Composable
private fun PlayPercent(plays: Boolean, sure: Boolean, percent: String) {
    Row(Modifier.width(PERCENT + 22.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.End)) {
        if (plays) Icon(Icons.Outlined.PlayCircle, stringResource(R.string.playable), tint = if (sure) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline, modifier = Modifier.size(18.dp))
        Text(percent, style = MaterialTheme.typography.bodySmall)
    }
}
