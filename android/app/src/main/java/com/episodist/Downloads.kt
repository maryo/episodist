package com.episodist

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.lazy.rememberLazyListState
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.zIndex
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
fun DownloadsScreen(pc: Pc, jobs: List<Job>) {
    val reachable by Watcher.reachable.collectAsState()
    // running or failed, by show and season (done ones a while, as the PC keeps them), in the
    // PC's order: who goes first (dragged here or in the PC's window)
    val groups = jobs
        .flatMap { j -> j.keys.map { it.season }.distinct().map { s -> Triple(j.keys.first().show, s, j) } }
        .groupBy { it.first to it.second }
        .map { (k, v) -> Group(v.first().third.show, k.first, k.second, v.map { it.third }.distinct()) }
    val keyOf = { g: Group -> "${g.showId}/${g.season}" }
    // the order shown: the PC's, or as being dragged (held after a drop till the PC tells it)
    var order by remember { mutableStateOf(groups) }
    var dragged by remember { mutableStateOf<String?>(null) }
    var offset by remember { mutableFloatStateOf(0f) }
    var held by remember { mutableStateOf<List<String>?>(null) }
    LaunchedEffect(groups) {
        if (dragged == null && (held == null || held == groups.map(keyOf))) {
            order = groups
            held = null
        } else if (dragged == null) {
            // (the dropped order kept, the PC's new details taken)
            order = held!!.mapNotNull { k -> groups.firstOrNull { keyOf(it) == k } } + groups.filter { keyOf(it) !in held!! }
        }
    }
    LaunchedEffect(held) {
        if (held != null) {
            kotlinx.coroutines.delay(5_000)
            held = null
            order = groups
        }
    }
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    Column(Modifier.fillMaxSize()) {
        if (!reachable) {
            Text(stringResource(R.string.unreachable), color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
        }
        if (groups.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(stringResource(R.string.nothing_downloading), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        } else {
            LazyColumn(state = list, contentPadding = PaddingValues(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                // held and dragged: the order changes (the higher, the sooner it downloads)
                items(order, key = keyOf) { g ->
                    val k = keyOf(g)
                    val dragging = k == dragged
                    Box(
                        Modifier
                            .zIndex(if (dragging) 1f else 0f)
                            .graphicsLayer {
                                translationY = if (dragging) offset else 0f
                                shadowElevation = if (dragging) 8f else 0f
                            }
                            .then(if (dragging) Modifier else Modifier.animateItem())
                            .pointerInput(k) {
                                detectDragGesturesAfterLongPress(
                                    onDragStart = {
                                        dragged = k
                                        offset = 0f
                                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                    },
                                    onDrag = { change, amount ->
                                        change.consume()
                                        offset += amount.y
                                        val items = list.layoutInfo.visibleItemsInfo
                                        val me = items.firstOrNull { it.key == k } ?: return@detectDragGesturesAfterLongPress
                                        val middle = me.offset + me.size / 2 + offset
                                        val over = items.firstOrNull { it.key != k && middle.toInt() in it.offset until it.offset + it.size }
                                        if (over != null) {
                                            val from = order.indexOfFirst { keyOf(it) == k }
                                            val to = order.indexOfFirst { keyOf(it) == over.key }
                                            if (from >= 0 && to >= 0) {
                                                order = order.toMutableList().apply { add(to, removeAt(from)) }
                                                // (it stays under the finger: its place moved by the other's)
                                                offset += me.offset - over.offset
                                            }
                                        }
                                    },
                                    onDragEnd = {
                                        dragged = null
                                        offset = 0f
                                        val now = order.map(keyOf)
                                        if (now != groups.map(keyOf)) {
                                            held = now
                                            scope.launch { runCatching { Api.order(pc, order.map { it.showId to it.season }) } }
                                        }
                                    },
                                    onDragCancel = {
                                        dragged = null
                                        offset = 0f
                                        order = groups
                                    },
                                )
                            },
                    ) { GroupCard(pc, g) }
                }
            }
        }
    }
}

@Composable
private fun GroupCard(pc: Pc, g: Group) {
    val scope = rememberCoroutineScope()
    var open by remember { mutableStateOf(false) }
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
        modifier = Modifier.fillMaxWidth().animateContentSize().clip(androidx.compose.foundation.shape.RoundedCornerShape(24.dp)).clickable { open = !open },
    ) {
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
                if (going.isNotEmpty() && !paused && going.any { !it.metadata }) Text(rate(rateNow), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (going.isNotEmpty() && total > 0) Text("${done * 100 / total} %", Modifier.width(PERCENT), style = MaterialTheme.typography.bodySmall, textAlign = androidx.compose.ui.text.style.TextAlign.End)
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
                            // (a column each: the ▶ and the percentages under one another)
                            Box(Modifier.size(18.dp)) {
                                if (playable) Icon(Icons.Outlined.PlayCircle, stringResource(R.string.playable), tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(18.dp))
                            }
                            val percent = when {
                                j.status is Status.Done -> "100 %"
                                file != null && file.third > 0 -> "${file.second * 100 / file.third} %"
                                else -> ""
                            }
                            Text(percent, Modifier.width(PERCENT), style = MaterialTheme.typography.bodySmall, textAlign = androidx.compose.ui.text.style.TextAlign.End)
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
