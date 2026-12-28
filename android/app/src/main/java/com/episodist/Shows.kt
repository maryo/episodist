package com.episodist

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Shows by name (TVmaze, asked on the PC), searched after a pause in typing. */
@Composable
fun SearchScreen(pc: Pc, open: (Show) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    var found by remember { mutableStateOf<List<Show>?>(null) }
    var busy by remember { mutableStateOf(false) }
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
    Column(Modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        OutlinedTextField(
            text, { text = it },
            placeholder = { Text(stringResource(R.string.search_hint)) },
            leadingIcon = { Icon(Icons.Filled.Search, null) },
            trailingIcon = { if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) },
            singleLine = true,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
        )
        val list = found
        if (list != null && list.isEmpty() && !busy) Text(stringResource(R.string.no_shows), Modifier.padding(8.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        LazyColumn {
            items(list ?: emptyList(), key = { it.id }) { s ->
                ListItem(headlineContent = { Text(s.label) }, modifier = Modifier.clickable { open(s) })
                HorizontalDivider()
            }
        }
    }
}

/** A show: its seasons (episodes had, missing), for each checked the releases found (one chosen),
 * the subtitles; Download. As the PC's "Download a show". */
@OptIn(ExperimentalMaterial3Api::class)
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
    val sentText = stringResource(R.string.sent)
    fun look(season: Int) {
        options[season] = null
        scope.launch {
            val o = runCatching { Api.options(pc, show.id, season) }.getOrElse { Options("failed", it.message ?: unreachable, emptyList(), emptyList()) }
            options[season] = o
            o.options.firstOrNull { it.chosen }?.let { picked[season] = it }
        }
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
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } ?: CircularProgressIndicator()
        }
        return
    }
    val wanted = list.filter { checked[it.number] == true }.mapNotNull { s -> picked[s.number]?.let { s.number to it } }
    val count = wanted.sumOf { (s, o) -> minOf(o.count, options[s]?.missing?.size ?: o.count) }
    Column(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(vertical = 4.dp)) {
            settings?.let { st ->
                if (!st.library) item { Text(stringResource(R.string.no_library), Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error) }
                else if (!st.prowlarr) item { Text(stringResource(R.string.no_prowlarr), Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error) }
            }
            items(list, key = { it.number }) { s ->
                val aired = s.episodes.count { it.aired }
                val missing = s.missing.size
                val can = missing > 0 && settings?.library == true && settings?.prowlarr == true
                val state = when {
                    aired == 0 -> stringResource(R.string.not_aired)
                    missing == 0 -> stringResource(R.string.all_had)
                    else -> stringResource(R.string.had_of, aired - missing, aired) + " · " + stringResource(R.string.missing_of, missing)
                }
                Column {
                    ListItem(
                        headlineContent = { Text(stringResource(R.string.season_n, s.number)) },
                        supportingContent = { Text(state) },
                        leadingContent = {
                            Checkbox(checked[s.number] == true, { on ->
                                checked[s.number] = on
                                if (on && options[s.number] == null) look(s.number)
                            }, enabled = can)
                        },
                        modifier = Modifier.clickable(enabled = can) {
                            val on = checked[s.number] != true
                            checked[s.number] = on
                            if (on && options[s.number] == null) look(s.number)
                        },
                    )
                    if (checked[s.number] == true) SeasonReleases(options[s.number], picked[s.number], { picked[s.number] = it }, { look(s.number) })
                }
            }
            // the subtitles fetched for what is downloaded (as each episode plays)
            settings?.takeIf { it.subtitles && it.languages.isNotEmpty() }?.let { st ->
                item {
                    Text(stringResource(R.string.subtitles), style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(start = 16.dp, top = 16.dp, bottom = 4.dp))
                }
                items(st.languages, key = { "lang-$it" }) { l ->
                    ListItem(
                        headlineContent = { Text(language(l)) },
                        leadingContent = { Checkbox(subtitles[l] == true, { subtitles[l] = it }) },
                        modifier = Modifier.clickable { subtitles[l] = subtitles[l] != true },
                    )
                }
            }
        }
        // Download (n): what is chosen
        Surface(tonalElevation = 2.dp) {
            Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.End) {
                Button(
                    {
                        sending = true
                        scope.launch {
                            try {
                                val n = Api.download(pc, show.id, wanted, subtitles.filterValues { it }.keys.toList())
                                // (said by the screen it goes back to: this one leaves)
                                done(sentText.format(n))
                            } catch (e: Exception) {
                                snackbar.showSnackbar(e.message ?: unreachable)
                            }
                            sending = false
                        }
                    },
                    enabled = count > 0 && !sending,
                ) { Text(if (count > 0) stringResource(R.string.download_n, count) else stringResource(R.string.download)) }
            }
        }
    }
}

/** A season's releases: being looked for; none (why); the options, one chosen (a menu). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SeasonReleases(o: Options?, picked: Option?, pick: (Option) -> Unit, again: () -> Unit) {
    Column(Modifier.padding(start = 72.dp, end = 16.dp, bottom = 8.dp)) {
        when {
            o == null -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                Text(stringResource(R.string.searching), style = MaterialTheme.typography.bodySmall)
            }
            o.state == "failed" -> Row(verticalAlignment = Alignment.CenterVertically) {
                Text(o.why ?: "", Modifier.weight(1f), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                IconButton(again) { Icon(Icons.Filled.Refresh, stringResource(R.string.refresh)) }
            }
            o.options.isEmpty() -> Text(stringResource(R.string.nothing_found), style = MaterialTheme.typography.bodySmall)
            else -> {
                var open by remember { mutableStateOf(false) }
                ExposedDropdownMenuBox(open, { open = it }) {
                    OutlinedTextField(
                        picked?.let { optionLine(it, o.missing.size) } ?: "",
                        {},
                        readOnly = true,
                        label = { Text(stringResource(R.string.release)) },
                        trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(open) },
                        textStyle = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
                    )
                    ExposedDropdownMenu(open, { open = false }) {
                        for (x in o.options) {
                            DropdownMenuItem(text = { Text(optionLine(x, o.missing.size), style = MaterialTheme.typography.bodySmall) }, onClick = { pick(x); open = false })
                        }
                    }
                }
            }
        }
    }
}

/** "DEPTH (1080p BluRay H.264), 10 of 10, 17 seeders, ~3,5 GB an episode" */
@Composable
private fun optionLine(o: Option, of: Int): String {
    val group = if (o.group.startsWith("=")) o.group.removePrefix("=") else o.group
    val parts = mutableListOf(stringResource(R.string.option_line, group, o.desc, o.count, of))
    o.seeders?.let { parts += stringResource(if (o.several) R.string.min_seeders_n else R.string.seeders_n, it.toInt()) }
    o.perEpisode?.let { parts += stringResource(R.string.per_episode, size(it)) }
    return parts.joinToString(", ")
}

@Composable
private fun language(code: String): String = when (code) {
    "cs" -> stringResource(R.string.lang_cs)
    "en" -> stringResource(R.string.lang_en)
    else -> java.util.Locale.forLanguageTag(code).displayLanguage.replaceFirstChar { it.uppercase() }
}

/** The library's shows missing aired episodes (looked through on the PC); one opened with its
 * seasons checked. */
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
                break
            }
            delay(2_000)
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(if (looking) stringResource(R.string.looking_library) else "", Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (looking) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            else IconButton({ refresh++ }) { Icon(Icons.Filled.Refresh, stringResource(R.string.refresh)) }
        }
        error?.let { Text(it, Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error) }
        val list = shows
        if (list != null && list.isEmpty() && !looking) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(stringResource(R.string.nothing_missing), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        LazyColumn {
            items(list ?: emptyList(), key = { it.show.id }) { m ->
                ListItem(
                    headlineContent = { Text(m.show.label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    supportingContent = {
                        val season = stringResource(R.string.season_n)
                        val new = stringResource(R.string.new_season)
                        Text(m.seasons.joinToString("\n") { (s, eps, isNew) ->
                            season.format(s) + (if (isNew) " ($new)" else "") + ": " + episodes(eps)
                        })
                    },
                    modifier = Modifier.clickable { open(m.show, m.seasons.map { it.first }.toSet()) },
                )
                HorizontalDivider()
            }
        }
    }
}
