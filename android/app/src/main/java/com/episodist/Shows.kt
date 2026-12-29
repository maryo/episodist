package com.episodist

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.outlined.Tv
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Shows by name (TVmaze, asked on the PC), searched after a pause in typing. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SearchScreen(pc: Pc, open: (Show) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    var found by remember { mutableStateOf<List<Show>?>(null) }
    var busy by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    LaunchedEffect(text) {
        if (text.trim().length < 2) {
            found = null
            return@LaunchedEffect
        }
        delay(300)
        busy = true
        found = runCatching { Api.shows(pc, text.trim()) }.getOrNull()
        busy = false
    }
    Column(Modifier.fillMaxSize()) {
        SearchField(text, { text = it }, stringResource(R.string.search_hint), busy)
        val list = found
        if (list != null && list.isEmpty() && !busy) Note(stringResource(R.string.no_shows))
        LazyColumn(contentPadding = PaddingValues(bottom = 16.dp)) {
            if (!list.isNullOrEmpty()) item {
                Group(null) {
                    for (s in list) row {
                        ListItem(
                            headlineContent = { Text(s.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                            supportingContent = s.label.removePrefix(s.name).trim().removeSurrounding("(", ")").takeIf { it.isNotEmpty() }?.let { { Text(it) } },
                            colors = rowColors(),
                            modifier = Modifier.clickable { open(s) },
                        )
                    }
                }
            }
        }
    }
}

/** The system's search field (as the Play store's, Files'): a pill. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SearchField(text: String, change: (String) -> Unit, hint: String, busy: Boolean = false) {
    val focus = LocalFocusManager.current
    Surface(
        shape = SearchBarDefaults.inputFieldShape,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp).fillMaxWidth(),
    ) {
        SearchBarDefaults.InputField(
            query = text,
            onQueryChange = change,
            onSearch = { focus.clearFocus() },
            expanded = false,
            onExpandedChange = {},
            placeholder = { Text(hint) },
            leadingIcon = { Icon(Icons.Filled.Search, null) },
            trailingIcon = { if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) },
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

/** A name without its accents, small: "Pokémon" found by "pokemon". */
private fun fold(s: String) = java.text.Normalizer.normalize(s, java.text.Normalizer.Form.NFD).replace(Regex("\\p{M}"), "").lowercase()

/** A show: its seasons (episodes had, missing), for each checked the release chosen (of those
 * found), the subtitles; Download. As the PC's "Download a show". */
@Composable
fun ShowScreen(pc: Pc, show: Show, checkedAtFirst: Set<Int>, snackbar: SnackbarHostState, done: (String?) -> Unit) {
    val scope = rememberCoroutineScope()
    var seasons by remember { mutableStateOf<List<Season>?>(null) }
    var settings by remember { mutableStateOf<PcSettings?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val checked = remember { mutableStateMapOf<Int, Boolean>() }
    val options = remember { mutableStateMapOf<Int, Options?>() }
    val picked = remember { mutableStateMapOf<Int, Option>() }
    val subtitles = remember { mutableStateMapOf<String, Boolean>() }
    var sending by remember { mutableStateOf(false) }
    val unreachable = stringResource(R.string.unreachable)
    val res = androidx.compose.ui.platform.LocalResources.current
    fun look(season: Int) {
        options[season] = null
        scope.launch {
            val o = runCatching { Api.options(pc, show.id, season) }.getOrElse { Options("failed", it.message ?: unreachable, emptyList(), emptyList()) }
            options[season] = o
            o.options.firstOrNull { it.chosen }?.let { picked[season] = it }
        }
    }
    fun toggle(season: Int) {
        val on = checked[season] != true
        checked[season] = on
        if (on && options[season] == null) look(season)
    }
    LaunchedEffect(show.id) {
        try {
            settings = Api.settings(pc)
            settings?.languages?.forEach { subtitles[it] = true }
            seasons = Api.seasons(pc, show.id).second
            for (s in checkedAtFirst) {
                checked[s] = true
                look(s)
            }
        } catch (e: ApiError) {
            error = e.message
        } catch (e: Exception) {
            error = unreachable
        }
    }
    val list = seasons
    if (list == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            error?.let { Note(it, error = true) } ?: CircularProgressIndicator()
        }
        return
    }
    val wanted = list.filter { checked[it.number] == true }.mapNotNull { s -> picked[s.number]?.let { s.number to it } }
    val count = wanted.sumOf { (s, o) -> minOf(o.count, options[s]?.missing?.size ?: o.count) }
    val st = settings
    val can = st?.library == true && st.prowlarr
    Box(Modifier.fillMaxSize()) {
        LazyColumn(contentPadding = PaddingValues(bottom = 96.dp)) {
            if (st != null && !st.library) item { Note(stringResource(R.string.no_library), error = true) }
            else if (st != null && !st.prowlarr) item { Note(stringResource(R.string.no_prowlarr), error = true) }
            item {
                Group(stringResource(R.string.seasons)) {
                    for (s in list) row {
                        val aired = s.episodes.count { it.aired }
                        val missing = s.missing.size
                        val enabled = can && missing > 0
                        val state = when {
                            aired == 0 -> stringResource(R.string.not_aired)
                            missing == 0 -> stringResource(R.string.all_had)
                            missing == aired -> pluralStringResource(R.plurals.whole_missing, missing, missing)
                            else -> stringResource(R.string.had_of, aired - missing, aired)
                        }
                        val on = checked[s.number] == true
                        // (greyed when there is nothing to download, as a setting that changes nothing)
                        val dim = Modifier.alpha(if (enabled) 1f else 0.38f)
                        ListItem(
                            headlineContent = { Text(stringResource(R.string.season_n, s.number), dim) },
                            supportingContent = { Text(state, dim) },
                            trailingContent = { Checkbox(on, null, enabled = enabled) },
                            colors = rowColors(),
                            modifier = Modifier.toggleable(on, enabled = enabled, role = Role.Checkbox) { toggle(s.number) },
                        )
                        if (on) Release(s.number, options[s.number], picked[s.number], { picked[s.number] = it }, { look(s.number) })
                    }
                }
            }
            // the subtitles fetched for what is downloaded (as each episode plays)
            st?.takeIf { it.subtitles && it.languages.isNotEmpty() }?.let { sub ->
                item {
                    Group(stringResource(R.string.subtitles)) {
                        for (l in sub.languages) row {
                            val on = subtitles[l] == true
                            ListItem(
                                headlineContent = { Text(language(l)) },
                                trailingContent = { Switch(on, null) },
                                colors = rowColors(),
                                modifier = Modifier.toggleable(on, role = Role.Switch) { subtitles[l] = it },
                            )
                        }
                    }
                }
            }
        }
        // Download (n): shown when there is something to download
        AnimatedVisibility(count > 0, Modifier.align(Alignment.BottomEnd).padding(16.dp), enter = scaleIn(), exit = scaleOut()) {
            ExtendedFloatingActionButton(
                text = { Text(stringResource(R.string.download_n, count)) },
                icon = {
                    if (sending) CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                    else Icon(Icons.Filled.Download, null)
                },
                onClick = {
                    if (sending) return@ExtendedFloatingActionButton
                    sending = true
                    scope.launch {
                        try {
                            val n = Api.download(pc, show.id, wanted, subtitles.filterValues { it }.keys.toList())
                            // (said by the screen it goes back to: this one leaves)
                            done(res.getQuantityString(R.plurals.sent, n, n))
                        } catch (e: Exception) {
                            snackbar.showSnackbar(e.message ?: unreachable)
                        }
                        sending = false
                    }
                },
            )
        }
    }
}

/** A checked season's release, under it: being looked for; none (why); the one chosen, others
 * picked in a dialog (as a setting's choice). */
@Composable
private fun Release(season: Int, o: Options?, picked: Option?, pick: (Option) -> Unit, again: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    val indent = Modifier.padding(start = 16.dp)
    when {
        o == null -> ListItem(
            headlineContent = { Text(stringResource(R.string.release)) },
            supportingContent = { Text(stringResource(R.string.searching)) },
            trailingContent = { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) },
            colors = rowColors(),
            modifier = indent,
        )
        o.state == "failed" -> ListItem(
            headlineContent = { Text(stringResource(R.string.release)) },
            supportingContent = { Text(o.why ?: "", color = MaterialTheme.colorScheme.error) },
            trailingContent = { TextButton(again) { Text(stringResource(R.string.try_again)) } },
            colors = rowColors(),
            modifier = indent,
        )
        o.options.isEmpty() -> ListItem(
            headlineContent = { Text(stringResource(R.string.release)) },
            supportingContent = { Text(stringResource(R.string.nothing_found)) },
            colors = rowColors(),
            modifier = indent,
        )
        else -> ListItem(
            headlineContent = { Text(stringResource(R.string.release)) },
            supportingContent = {
                picked?.let { p ->
                    Column {
                        OptionTitle(p)
                        Text(optionDetail(p, o.missing.size))
                    }
                }
            },
            colors = rowColors(),
            modifier = indent.clickable { open = true },
        )
    }
    if (open && o != null) {
        AlertDialog(
            onDismissRequest = { open = false },
            title = { Text(stringResource(R.string.release_for, season)) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    for (x in o.options) {
                        val selected = x == picked
                        Row(
                            Modifier.fillMaxWidth().selectable(selected, role = Role.RadioButton) { pick(x); open = false }.padding(vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(selected, null)
                            Column(Modifier.padding(start = 16.dp)) {
                                OptionTitle(x)
                                Text(optionDetail(x, o.missing.size), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                // (no group in its name: the name itself, to tell it apart)
                                if (x.group.startsWith("=")) Text(nameRest(x.group.removePrefix("=")), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton({ open = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

/** A release's name without the show and the episode it starts with ("Tulsa King S04E10 1080p
 * CHS&ENG": "1080p CHS&ENG"): what tells it apart. */
private fun nameRest(name: String): String {
    val m = Regex("""(?i)\bS\d{1,2}(?:[ .-]?E\d{1,3}(?:[ .-]?E?\d{1,3})*)?\b[ .-]*""").find(name) ?: return name
    return name.substring(m.range.last + 1).ifBlank { name }
}

/** "DEPTH  1080p BluRay H.264": the group, what it is beside it smaller and grey. */
@Composable
private fun OptionTitle(o: Option) {
    val group = if (o.group.startsWith("=")) stringResource(R.string.no_group) else o.group
    val grey = MaterialTheme.colorScheme.onSurfaceVariant
    val small = MaterialTheme.typography.bodyMedium.fontSize
    Text(
        androidx.compose.ui.text.buildAnnotatedString {
            append(group)
            if (o.desc.isNotEmpty()) {
                append("  ")
                withStyle(androidx.compose.ui.text.SpanStyle(color = grey, fontSize = small)) { append(o.desc) }
            }
        },
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurface,
    )
}

/** "17 seeders, 3.5 GB/episode, picture: good" */
@Composable
private fun optionDetail(o: Option, of: Int): String {
    // (what it has said only when it lacks some)
    val parts = mutableListOf<String>()
    if (o.count < of) parts += stringResource(R.string.has_missing_of, o.count, of)
    // (the group the season's episodes came from)
    if (o.same) parts.add(0, stringResource(R.string.same_as_yours))
    o.seeders?.let { n -> parts += pluralStringResource(if (o.several) R.plurals.min_seeders_n else R.plurals.seeders_n, n.toInt(), n.toInt()) }
    o.perEpisode?.let { parts += stringResource(R.string.per_episode, size(it)) }
    // how good its picture likely is (by its bit rate, the codec counted in)
    when (o.picture) {
        "poor" -> R.string.picture_poor
        "good" -> R.string.picture_good
        "very_good" -> R.string.picture_very_good
        "excellent" -> R.string.picture_excellent
        "needlessly_big" -> R.string.picture_needlessly_big
        else -> null
    }?.let { parts += stringResource(it) }
    return parts.joinToString(", ")
}

@Composable
private fun language(code: String): String = when (code) {
    "cs" -> stringResource(R.string.lang_cs)
    "en" -> stringResource(R.string.lang_en)
    else -> java.util.Locale.forLanguageTag(code).displayLanguage.replaceFirstChar { it.uppercase() }
}

/** The library's shows missing aired episodes (looked through on the PC; again by pulling
 * down); one opened with its seasons checked. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MissingScreen(pc: Pc, open: (Show, Set<Int>) -> Unit) {
    var looking by remember { mutableStateOf(true) }
    var shows by remember { mutableStateOf<List<Missing>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }
    val unreachable = stringResource(R.string.unreachable)
    LaunchedEffect(refresh) {
        var again = refresh > 0
        while (true) {
            try {
                val (l, s) = Api.missing(pc, again)
                again = false
                looking = l
                shows = s
                error = null
                if (!l) break
            } catch (e: Exception) {
                error = (e as? ApiError)?.message ?: unreachable
                looking = false
                break
            }
            delay(2_000)
        }
    }
    val res = androidx.compose.ui.platform.LocalResources.current
    var filter by rememberSaveable { mutableStateOf("") }
    val list = shows
    Column(Modifier.fillMaxSize()) {
    // (a big library: its shows filtered by name; the field stays as the list scrolls)
    if (!list.isNullOrEmpty() && list.size > 5) SearchField(filter, { filter = it }, stringResource(R.string.filter_hint))
    PullToRefreshBox(isRefreshing = looking, onRefresh = { looking = true; refresh++ }, modifier = Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
            error?.let { item { Note(it, error = true) } }
            if (looking && list.isNullOrEmpty()) item { Note(stringResource(R.string.looking_library)) }
            if (list != null && list.isEmpty() && !looking) item { Note(stringResource(R.string.nothing_missing)) }
            val shown = list?.filter { filter.isBlank() || fold(it.show.name).contains(fold(filter.trim())) }
            if (!shown.isNullOrEmpty()) item {
                Group(null) {
                    for (m in shown) row {
                        ListItem(
                            headlineContent = { Text(m.show.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                            supportingContent = {
                                // "Season 7: episode 6 missing", "Season 2: all missing (13 episodes)"
                                Text(m.seasons.joinToString("\n") { (s, eps, whole) ->
                                    res.getString(R.string.season_n, s) + ": " + when {
                                        whole -> res.getQuantityString(R.plurals.whole_missing, eps.size, eps.size)
                                        eps.size == 1 -> res.getString(R.string.missing_episode, eps[0].toString())
                                        else -> res.getString(R.string.missing_episodes, episodes(eps))
                                    }
                                })
                            },
                            colors = rowColors(),
                            modifier = Modifier.clickable { open(m.show, m.seasons.map { it.first }.toSet()) },
                        )
                    }
                }
            }
        }
    }
    }
}
