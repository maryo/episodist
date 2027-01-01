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
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.automirrored.filled.StarHalf
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.material.icons.outlined.Tv
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.background
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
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
    // (the seasons whose option was picked by hand: kept; the others follow the PC's first)
    val byHand = remember { mutableStateMapOf<Int, Boolean>() }
    val subtitles = remember { mutableStateMapOf<String, Boolean>() }
    var sending by remember { mutableStateOf(false) }
    val unreachable = stringResource(R.string.unreachable)
    val res = androidx.compose.ui.platform.LocalResources.current
    fun look(season: Int) {
        options[season] = null
        byHand.remove(season)
        scope.launch {
            val o = runCatching { Api.options(pc, show.id, season) }.getOrElse { Options("failed", it.message ?: unreachable, emptyList(), emptyList()) }
            options[season] = o
            o.options.firstOrNull { it.chosen }?.let { picked[season] = it }
        }
    }
    // a season's options told anew as its releases' seeders are learned on the PC (the one picked
    // kept, its numbers anew)
    val context = androidx.compose.ui.platform.LocalContext.current
    LaunchedEffect(show.id) {
        Watcher.jobs(context, pc)
        Watcher.seasonOptions.collect { e ->
            if (e.id != show.id || options[e.season] == null) return@collect
            options[e.season] = e.options
            if (byHand[e.season] == true) picked[e.season]?.let { p -> e.options.options.firstOrNull { it.group == p.group && it.quality == p.quality }?.let { picked[e.season] = it } }
            else e.options.options.firstOrNull { it.chosen }?.let { picked[e.season] = it }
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
            val got = Api.seasons(pc, show.id).second
            seasons = got
            // (one season to download: checked, searched at once, opened from the missing ones or
            // found by a search alike; several: none, each searched only when checked, so many
            // seasons do not search all at once)
            val one = checkedAtFirst.takeIf { it.isNotEmpty() } ?: got.filter { it.missing.isNotEmpty() }.map { it.number }.toSet()
            if (one.size == 1) for (s in one) {
                checked[s] = true
                look(s)
            }
        } catch (e: ApiError) {
            error = e.message
        } catch (e: Exception) {
            error = unreachable
        }
    }
    // (a season none of whose episodes aired yet: not shown, nothing to do with it; unless its
    // first one airs within a week: shown greyed, when it airs said)
    val week = System.currentTimeMillis() / 1000 + 7 * 86_400
    val list = seasons?.filter { s -> s.episodes.any { it.aired } || (s.firstAirs ?: Long.MAX_VALUE) <= week }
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
                        // (on one line, short, at its right: most seasons are missing whole or had
                        // whole, so a whole one says just how many episodes it brings)
                        val airs = s.firstAirs
                        val state = when {
                            airs != null -> airsWhen(airs)
                            missing == 0 -> stringResource(R.string.all_had_short)
                            missing == aired -> pluralStringResource(R.plurals.n_episodes, missing, missing)
                            else -> stringResource(R.string.missing_of, missing, aired)
                        }
                        val on = checked[s.number] == true
                        // (greyed when there is nothing to download, as a setting that changes nothing)
                        val dim = Modifier.alpha(if (enabled) 1f else 0.38f)
                        ListItem(
                            headlineContent = { Text(stringResource(R.string.season_n, s.number), dim) },
                            trailingContent = {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                    Text(state, dim, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    Checkbox(on, null, enabled = enabled)
                                }
                            },
                            colors = rowColors(),
                            modifier = Modifier.toggleable(on, enabled = enabled, role = Role.Checkbox) { toggle(s.number) },
                        )
                        if (on) Release(show.id, s.number, options[s.number], picked[s.number], { picked[s.number] = it; byHand[s.number] = true; scope.launch { runCatching { Api.picked(pc, show.id, s.number, it) } } }, { look(s.number) })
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
                                // (a check box, as the seasons above: both chosen for the download)
                                trailingContent = { Checkbox(on, null) },
                                colors = rowColors(),
                                modifier = Modifier.toggleable(on, role = Role.Checkbox) { subtitles[l] = it },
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
private fun Release(showId: Long, season: Int, o: Options?, picked: Option?, pick: (Option) -> Unit, again: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    // (in the season's tile, under its name: a box of its own, lighter, as an attachment
    // in a mail of Gmail: the season's part, not another row)
    Surface(
        shape = androidx.compose.foundation.shape.RoundedCornerShape(20.dp),
        // (the lightest surface, a fine outline: seen apart from the tile, in a dark theme and a light one)
        color = MaterialTheme.colorScheme.surfaceBright,
        border = androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
    ) {
    when {
        o == null -> ListItem(
            headlineContent = {
                // what the PC does for it now
                val phase = Watcher.phases.collectAsState().value[showId to season]
                Text(stringResource(when (phase) { "checking" -> R.string.checking_releases; else -> R.string.searching }), style = MaterialTheme.typography.bodyMedium)
            },
            trailingContent = { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) },
            colors = rowColors(),
        )
        o.state == "failed" -> ListItem(
            headlineContent = { Text(if (o.whyCode == "prowlarr_down") stringResource(R.string.prowlarr_down, o.address ?: "") else o.why ?: "", color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium) },
            trailingContent = { TextButton(again) { Text(stringResource(R.string.try_again)) } },
            colors = rowColors(),
        )
        o.options.isEmpty() -> ListItem(
            headlineContent = { Text(stringResource(R.string.nothing_found), style = MaterialTheme.typography.bodyMedium) },
            colors = rowColors(),
        )
        // (no label, as an attachment has none: a download icon says it is what will be
        // downloaded; small and close to the text, not a list item's wide icon column)
        else -> Row(
            Modifier.fillMaxWidth().clickable { open = true }.padding(start = 14.dp, end = 14.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Filled.Download, stringResource(R.string.release), tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
            Column(Modifier.weight(1f)) { picked?.let { OptionLines(it, o.missing.size, LocalContentColor.current) } }
            // (▾, as a drop-down choice has it: tapped, the others; each one's page in there, ↗)
            Icon(Icons.Filled.ArrowDropDown, null, tint = LocalContentColor.current.copy(alpha = 0.8f))
        }
    }
    }
    if (open && o != null) {
        // (as the quick settings' Internet dialog: nearly the screen's width, the one taken on a
        // big rounded tile, the others as rows with the same room inside)
        AlertDialog(
            onDismissRequest = { open = false },
            properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false),
            // (at most 75 % of the app's height, about as the Internet dialog is high (69 % of the whole
            // screen, the system's bars in it): the screen behind it still seen, a dialog; a
            // longer list scrolls)
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).heightIn(max = (androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp * 0.75f).dp),
            title = { Text(stringResource(R.string.release_for, season)) },
            text = {
                // (opened, scrolled to the one taken: at the top, the order as it is)
                val scroll = rememberScrollState()
                var takenAt by remember { mutableStateOf<Int?>(null) }
                LaunchedEffect(takenAt) { takenAt?.let { scroll.scrollTo(it) } }
                Column(Modifier.verticalScroll(scroll)) {
                    for (x in o.options) {
                        val selected = x == picked
                        // (a simple dialog's choice: tapped, taken and closed, no radio button; the one
                        // taken now on a tinted ground)
                        // (into the dialog's margin, 8 dp each side: 16 dp from its edge, as the
                        // Internet dialog's tiles; room inside on both sides, the ↗ and its badge in it)
                        Row(
                            Modifier.wideBy(8.dp)
                                .then(if (selected && takenAt == null) Modifier.onGloballyPositioned { takenAt = it.positionInParent().y.toInt() } else Modifier)
                                // (rounded less than the Internet dialog's: our rows are three lines high)
                                .clip(androidx.compose.foundation.shape.RoundedCornerShape(16.dp))
                                .background(if (selected) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
                                .selectable(selected, role = Role.RadioButton) { pick(x); open = false }
                                .padding(start = 20.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                OptionLines(x, o.missing.size, if (selected) MaterialTheme.colorScheme.onSecondaryContainer else MaterialTheme.colorScheme.onSurface)
                            }
                            // its page at its source (several, one an episode: a menu of them)
                            x.pages.takeIf { it.isNotEmpty() }?.let { PagesButton(it, nudge = false, compact = true) }
                        }
                    }
                }
            },
            confirmButton = {},
            // (closed, the one taken kept: nothing to cancel, a release is taken as it is tapped)
            dismissButton = { TextButton({ open = false }) { Text(stringResource(R.string.close)) } },
        )
    }
}

/** ↗: a release's page at its source, opened in the browser; several (one an episode): a menu. */
@Composable
private fun PagesButton(pages: List<Page>, nudge: Boolean = true, compact: Boolean = false) {
    val context = androidx.compose.ui.platform.LocalContext.current
    var menu by remember { mutableStateOf(false) }
    val go = { url: String -> runCatching { context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(url))) } }
    Box {
        val button = (if (nudge) Modifier.offset(x = 12.dp) else Modifier).then(if (compact) Modifier.size(36.dp) else Modifier)
        // (moved right by half its touch area: the icon under the checkboxes above)
        IconButton({ if (pages.size == 1) go(pages[0].url) else menu = true }, button) {
            Icon(Icons.AutoMirrored.Filled.OpenInNew, stringResource(R.string.release_page))
        }
        // (several: how many on a badge over the button's bottom right corner, the icon's arrow at
        // its top right left to show; outside the button, which clips what is in it to a circle;
        // the icon's own grey with the number in the ground's colour; a menu of them. One: its
        // page at once)
        if (pages.size > 1) Badge(
            modifier = Modifier.align(Alignment.BottomEnd).then(if (nudge) Modifier.offset(x = 12.dp) else Modifier),
            containerColor = LocalContentColor.current,
            contentColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        ) { Text(pages.size.toString()) }
        DropdownMenu(menu, { menu = false }) {
            // (each: the episodes it brings and its size on one line, all from one source; from
            // several, each one's source and size under it; the episodes not known: its name)
            val oneSource = pages.map { it.source }.distinct().size <= 1
            for (p in pages) DropdownMenuItem(
                text = {
                    val episodes = if (p.episodes.size == 1) stringResource(R.string.episode_n, p.episodes[0]) else if (p.episodes.isNotEmpty()) stringResource(R.string.episodes_n, ranges(p.episodes)) else null
                    val grey = MaterialTheme.colorScheme.onSurfaceVariant
                    when {
                        episodes == null -> Text(p.title, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        oneSource -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                            Text(episodes, Modifier.weight(1f, fill = false))
                            if (p.size > 0) Text(size(p.size), style = MaterialTheme.typography.bodySmall, color = grey)
                        }
                        else -> Column {
                            Text(episodes)
                            val under = listOfNotNull(p.source.ifEmpty { null }, if (p.size > 0) size(p.size) else null).joinToString(", ")
                            if (under.isNotEmpty()) Text(under, style = MaterialTheme.typography.bodySmall, color = grey)
                        }
                    }
                },
                onClick = { menu = false; go(p.url) },
            )
        }
    }
}

/** A release, a line each: its group (none: left out), what it is ("1080p WEB-DL H.264";
 * without a group, what else its name says beside), its seeders and size, its picture in stars. */
@Composable
private fun OptionLines(o: Option, of: Int, text: Color = MaterialTheme.colorScheme.onSurface) {
    // (in the colour given: on a selected tile, its own; the second lines a little fainter)
    val grey = if (text == MaterialTheme.colorScheme.onSurface) MaterialTheme.colorScheme.onSurfaceVariant else text.copy(alpha = 0.8f)
    val small = MaterialTheme.typography.bodyMedium
    val noGroup = o.group.startsWith("=")
    // (without a group, what else its name says on a line of its own, no dash needed)
    val what = listOfNotNull(o.desc.ifEmpty { null }, if (noGroup) o.rest?.ifEmpty { null } else null).joinToString("\n")
        .ifEmpty { if (noGroup) o.group.removePrefix("=") else "" }
    Column {
        // (the stars at the right of the first line, a column of them down the list; the lines
        // under it the whole width. A long name without a group: two lines, the rest on its page)
        // (without a group, the name's first line beside the stars, the rest under them the whole
        // width: where the first line ends known once it is laid out)
        var cut by remember(what) { mutableStateOf<Int?>(null) }
        // (the stars on the text's baseline, as its capitals: their bottom a little above theirs)
        Row {
            if (noGroup) Text(what, Modifier.weight(1f).alignByBaseline(), style = small, color = grey, maxLines = 1, onTextLayout = { cut = it.getLineEnd(0, visibleEnd = true) })
            else Text(if (o.community != null) "${o.group} (${o.community})" else o.group, Modifier.weight(1f).alignByBaseline(), style = MaterialTheme.typography.bodyLarge, color = text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            // (a little higher still: looks in the middle of the capitals)
            PictureStars(o.picture, o.halfStars, Modifier.alignBy { it.measuredHeight * 7 / 8 }.offset(y = (-1).dp))
        }
        val rest = if (noGroup) cut?.let { what.substring(it.coerceAtMost(what.length)).trimStart() } ?: "" else what
        if (rest.isNotEmpty()) Text(rest, style = small, color = grey, maxLines = 2, overflow = TextOverflow.Ellipsis)
        Text(optionFacts(o, of, grey), style = small, color = grey)
    }
}

/** "same as your episodes, 3 of the 4 missing, ~49 seeders, 2.8 GB/episode" */
@Composable
private fun optionFacts(o: Option, of: Int, grey: Color = MaterialTheme.colorScheme.onSurfaceVariant): androidx.compose.ui.text.AnnotatedString {
    // (each part, and whether it is said dimmer: the least sure)
    val parts = mutableListOf<Pair<String, Boolean>>()
    // (the group the season's episodes came from)
    if (o.same) parts += stringResource(R.string.same_as_yours) to false
    // (a pack that may hold only some: as many files as said; else what it has, when it lacks some)
    if (o.short != null) parts += pluralStringResource(R.plurals.only_files_n, o.short.first, o.short.first) + " " + pluralStringResource(R.plurals.for_episodes_n, o.short.second, o.short.second) to false
    // (lacking some: which it has, short: "jen díl 5", "jen díly 1–3, 5")
    else if (o.count < of && o.has.isNotEmpty()) parts += (if (o.has.size == 1) stringResource(R.string.only_episode, o.has[0]) else stringResource(R.string.only_episodes, ranges(o.has))) to false
    else if (o.count < of) parts += stringResource(R.string.has_missing_of, o.count, of) to false
    // seeders: asked who shares them all, as many (the fewest when several); else about as many,
    // as the source says or some were found to have; an old torrent's number, dimmer
    when {
        o.seeders != null -> {
            val n = o.seeders.toInt()
            parts += (if (o.seedersBy == "checked") pluralStringResource(if (o.several && n > 0) R.plurals.min_seeders_n else R.plurals.seeders_n, n, n)
            else "~" + pluralStringResource(R.plurals.seeders_n, n, n)) to false
        }
        o.seedersBy == "asking" -> parts += stringResource(R.string.asking_seeders) to false
        o.said != null -> {
            val n = o.said.toInt()
            parts += "~" + pluralStringResource(R.plurals.seeders_n, n, n) to true
        }
        else -> parts += stringResource(R.string.seeders_unknown) to false
    }
    // (bigger than its picture needs: a mammoth, kept on the size's line; said to a screen
    // reader by the stars)
    o.perEpisode?.let { parts += stringResource(R.string.per_episode, size(it)) + (if (o.picture == "needlessly_big") "\u00A0🦣" else "") to false }
    val dim = grey.copy(alpha = grey.alpha * 0.6f)
    return buildAnnotatedString {
        parts.forEachIndexed { i, (t, dimmer) ->
            if (i > 0) append(", ")
            if (dimmer) withStyle(SpanStyle(color = dim)) { append(t) } else append(t)
        }
    }
}

/** How good its picture likely is (by its bit rate, the codec counted in): "★★★★☆", said in
 * words to a screen reader ("needlessly big" is said among the facts). Not known: nothing. */
@Composable
private fun PictureStars(picture: String?, halfStars: Int?, modifier: Modifier = Modifier) {
    val (stars, said) = when (picture) {
        "poor" -> 1 to R.string.picture_poor
        "fair" -> 2 to R.string.picture_fair
        "good" -> 3 to R.string.picture_good
        "very_good" -> 4 to R.string.picture_very_good
        "excellent" -> 5 to R.string.picture_excellent
        "needlessly_big" -> 5 to R.string.picture_needlessly_big
        else -> return
    }
    val description = stringResource(said)
    Row(
        modifier.padding(start = 8.dp).semantics(mergeDescendants = true) { contentDescription = description },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // (in halves when told: "4.5" a half star, as Google Play)
        val halves = halfStars ?: (stars * 2)
        repeat(5) { i ->
            val icon = when {
                halves >= (i + 1) * 2 -> Icons.Filled.Star
                halves == i * 2 + 1 -> Icons.AutoMirrored.Filled.StarHalf
                else -> Icons.Outlined.StarOutline
            }
            Icon(
                icon,
                null,
                Modifier.size(16.dp),
                tint = if (halves > i * 2) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline,
            )
        }
    }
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
    val unseen by News.unseen.collectAsState()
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
            // (those told new and not looked at yet on top, by themselves; the rest as ever)
            val (fresh, rest) = (shown ?: emptyList()).partition { m -> m.seasons.any { (s, eps, _) -> eps.any { News.key(m.show.id, s, it) in unseen } } }
            val missingRow: @Composable (Missing) -> Unit = { m ->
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
            if (fresh.isNotEmpty()) item {
                Group(stringResource(R.string.channel_news)) { for (m in fresh) row { missingRow(m) } }
            }
            if (rest.isNotEmpty()) item {
                Group(if (fresh.isNotEmpty()) stringResource(R.string.missing_others) else null) { for (m in rest) row { missingRow(m) } }
            }
        }
    }
    }
}

/** When an episode airs, in the phone's time: "dnes, 21:00", "zítra, 3:00", "za 4 dny". */
@Composable
private fun airsWhen(at: Long): String {
    val zone = java.time.ZoneId.systemDefault()
    val time = java.time.Instant.ofEpochSecond(at).atZone(zone)
    val days = java.time.temporal.ChronoUnit.DAYS.between(java.time.LocalDate.now(zone), time.toLocalDate()).toInt()
    val clock = time.toLocalTime().format(java.time.format.DateTimeFormatter.ofPattern("H:mm"))
    return when (days) {
        0 -> stringResource(R.string.airs_today, clock)
        1 -> stringResource(R.string.airs_tomorrow, clock)
        else -> pluralStringResource(R.plurals.airs_in_days, days, days)
    }
}

/** Episodes' numbers short: "1–3, 5". */
private fun ranges(n: List<Int>): String {
    val sorted = n.sorted()
    val out = mutableListOf<String>()
    var i = 0
    while (i < sorted.size) {
        var j = i
        while (j + 1 < sorted.size && sorted[j + 1] == sorted[j] + 1) j++
        out += if (j > i + 1) "${sorted[i]}–${sorted[j]}" else if (j == i + 1) "${sorted[i]}, ${sorted[j]}" else "${sorted[i]}"
        i = j + 1
    }
    return out.joinToString(", ")
}

/** The whole width and `by` more on each side (into a dialog's margin). */
private fun Modifier.wideBy(by: androidx.compose.ui.unit.Dp): Modifier = layout { measurable, constraints ->
    val extra = by.roundToPx() * 2
    val wide = constraints.copy(minWidth = constraints.maxWidth + extra, maxWidth = constraints.maxWidth + extra)
    val placeable = measurable.measure(wide)
    layout(constraints.maxWidth, placeable.height) { placeable.place(-extra / 2, 0) }
}
