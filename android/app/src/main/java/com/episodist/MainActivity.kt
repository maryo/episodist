package com.episodist

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Tv
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Tv
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/** A pairing link opened (the QR code scanned by the camera): episodist://pair?h=…&p=…&c=… */
val pairingLink = MutableStateFlow<Uri?>(null)

class MainActivity : ComponentActivity() {
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        intent.getIntExtra("tab", -1).takeIf { it >= 0 }?.let { opening.value = it }
        linked(intent)
    }

    private fun linked(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme == "episodist" && uri.host == "pair") pairingLink.value = uri
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // the notifications; the home network (Android 17: the PC)
        val asked = mutableListOf<String>()
        if (Build.VERSION.SDK_INT >= 33) asked += Manifest.permission.POST_NOTIFICATIONS
        if (Build.VERSION.SDK_INT >= 37) asked += "android.permission.ACCESS_LOCAL_NETWORK"
        if (asked.isNotEmpty()) requestPermissions(asked.toTypedArray(), 1)
        linked(intent)
        // (opened from a notification of new episodes: the Missing tab)
        opening.value = intent?.getIntExtra("tab", -1)?.takeIf { it >= 0 }
        // the library's new episodes, asked of the PC once a day
        News.load(this)
        News.schedule(this)
        setContent {
            val dark = androidx.compose.foundation.isSystemInDarkTheme()
            val colors = if (Build.VERSION.SDK_INT >= 31) {
                if (dark) dynamicDarkColorScheme(this) else dynamicLightColorScheme(this)
            } else if (dark) darkColorScheme() else lightColorScheme()
            MaterialTheme(colorScheme = colors) { App() }
        }
    }
}

/** A tab to open, asked by a notification (new episodes: Missing). */
val opening = kotlinx.coroutines.flow.MutableStateFlow<Int?>(null)

@Composable
fun App() {
    val context = LocalContext.current
    var pc by remember { mutableStateOf(Api.load(context)) }
    val link by pairingLink.collectAsState()
    // paired (or a QR code scanned): the app; else pairing
    val current = pc
    if (current == null || link != null) {
        Pairing(link) { paired ->
            pairingLink.value = null
            if (paired != null) {
                Api.save(context, paired)
                pc = paired
            }
        }
    } else {
        Main(current) {
            Api.forget(context)
            pc = null
        }
    }
}

/** Pairing: the PCs with Episodist found on the network (one picked, its code typed), or an
 * address typed by hand; or all of it from the QR code's link. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Pairing(link: Uri?, done: (Pc?) -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var host by rememberSaveable(link) { mutableStateOf(link?.getQueryParameter("h") ?: "") }
    var port by rememberSaveable(link) { mutableStateOf(link?.getQueryParameter("p") ?: "8471") }
    var code by rememberSaveable(link) { mutableStateOf(link?.getQueryParameter("c") ?: "") }
    var name by rememberSaveable(link) { mutableStateOf(link?.getQueryParameter("n") ?: "") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var found by remember { mutableStateOf<List<Triple<String, String, Int>>?>(null) }
    var byHand by rememberSaveable { mutableStateOf(false) }
    val unreachable = stringResource(R.string.unreachable)
    val notOurs = stringResource(R.string.not_pairing_qr)
    val noScanner = stringResource(R.string.no_scanner)
    fun go() {
        busy = true
        error = null
        scope.launch {
            try {
                val p = port.trim().toIntOrNull() ?: 8471
                val key = Api.pair(host.trim(), p, code, Build.MODEL ?: "Android")
                done(Pc(host.trim(), p, key, name.ifEmpty { host.trim() }))
            } catch (e: ApiError) {
                error = e.message
            } catch (e: Exception) {
                error = unreachable
            }
            busy = false
        }
    }
    // (a QR code scanned: paired at once)
    LaunchedEffect(link) { if (link != null && host.isNotEmpty() && code.isNotEmpty()) go() }
    // the PCs announcing themselves on the network, as they come (the first one picked)
    LaunchedEffect(Unit) {
        Api.discover(context).collect { list ->
            found = list
            if (host.isEmpty() && !byHand) list.firstOrNull()?.let { (n, h, p) -> host = h; name = n; port = p.toString() }
        }
    }
    Scaffold(topBar = { TopAppBar(title = { Text(stringResource(R.string.pair_title)) }) }) { pad ->
        Column(Modifier.padding(pad).padding(16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.pair_text), style = MaterialTheme.typography.bodyMedium)
            // the QR code Episodist shows on the PC: everything at once, paired
            FilledTonalButton({
                val options = com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions.Builder()
                    .setBarcodeFormats(com.google.mlkit.vision.barcode.common.Barcode.FORMAT_QR_CODE).build()
                com.google.mlkit.vision.codescanner.GmsBarcodeScanning.getClient(context, options).startScan()
                    .addOnSuccessListener { scanned ->
                        val u = scanned.rawValue?.let(Uri::parse)
                        if (u?.scheme == "episodist" && u.host == "pair" && u.getQueryParameter("h") != null) {
                            host = u.getQueryParameter("h") ?: ""
                            port = u.getQueryParameter("p") ?: "8471"
                            code = u.getQueryParameter("c") ?: ""
                            name = u.getQueryParameter("n") ?: host
                            byHand = false
                            go()
                        } else {
                            error = notOurs
                        }
                    }
                    // (no Google Play services: the camera app opens the QR code's link in Episodist)
                    .addOnFailureListener { error = noScanner }
            }, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Filled.QrCodeScanner, null, Modifier.size(ButtonDefaults.IconSize))
                Spacer(Modifier.width(ButtonDefaults.IconSpacing))
                Text(stringResource(R.string.scan_qr))
            }
            // the PCs found: one picked
            Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                Text(stringResource(R.string.pcs_found), style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
                // (looked for all the time: a PC turned on shows up)
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            }
            val list = found
            if (list != null && list.isEmpty()) Text(stringResource(R.string.no_pcs), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Column {
                for ((n, h, p) in list ?: emptyList()) {
                    ListItem(
                        headlineContent = { Text(n) },
                        supportingContent = { Text(h) },
                        leadingContent = { RadioButton(host == h && !byHand, { host = h; name = n; port = p.toString(); byHand = false }) },
                        modifier = Modifier.clickable { host = h; name = n; port = p.toString(); byHand = false },
                    )
                }
            }
            // an address typed (not found: another network, another port)
            if (byHand) {
                OutlinedTextField(host, { host = it; name = "" }, label = { Text(stringResource(R.string.address)) }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri))
                OutlinedTextField(port, { port = it }, label = { Text(stringResource(R.string.port)) }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
            } else {
                TextButton({ byHand = true; host = "" }) { Text(stringResource(R.string.by_hand)) }
            }
            OutlinedTextField(code, { code = it.filter(Char::isDigit).take(6) }, label = { Text(stringResource(R.string.code)) }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                supportingText = { Text(stringResource(R.string.code_where)) },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword))
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Button({ go() }, enabled = !busy && host.isNotBlank() && code.length == 6, modifier = Modifier.align(androidx.compose.ui.Alignment.End)) {
                Text(stringResource(if (busy) R.string.pairing else R.string.pair))
            }
        }
    }
}

/** The app paired: Downloads, Shows, Missing at the bottom. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Main(pc: Pc, unpair: () -> Unit) {
    val context = LocalContext.current
    var tab by rememberSaveable { mutableIntStateOf(0) }
    val open by opening.collectAsState()
    LaunchedEffect(open) { open?.let { tab = it; opening.value = null } }
    // (the new episodes looked at: once the Missing tab is left, its badge and marks gone)
    val unseen by News.unseen.collectAsState()
    var wasMissing by remember { mutableStateOf(false) }
    LaunchedEffect(tab) {
        if (wasMissing && tab != 2) News.seen(context)
        wasMissing = tab == 2
    }
    var asking by remember { mutableStateOf(false) }
    // a show opened (from Shows or Missing), the seasons to check in it
    var opened by remember { mutableStateOf<Pair<Show, Set<Int>>?>(null) }
    val jobs by remember(pc) { Watcher.jobs(context, pc) }.collectAsState()
    // (the PC's other addresses learned, for away from home)
    LaunchedEffect(pc) { Api.learnAddresses(pc) }
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    // (the system's back: from a show to the list)
    androidx.activity.compose.BackHandler(opened != null) { opened = null }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(opened?.first?.name ?: "Episodist") },
                navigationIcon = {
                    if (opened != null) IconButton({ opened = null }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back)) }
                },
                actions = {
                    // (rarely wanted: in the overflow menu, as apps keep such)
                    if (opened == null) {
                        var menu by remember { mutableStateOf(false) }
                        IconButton({ menu = true }) { Icon(Icons.Filled.MoreVert, stringResource(R.string.more)) }
                        DropdownMenu(menu, { menu = false }) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.unpair)) },
                                leadingIcon = { Icon(Icons.Outlined.LinkOff, null) },
                                onClick = { menu = false; asking = true },
                            )
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
        bottomBar = {
            // on the screen's own colour (not raised): the icons outlined, the chosen one
            // filled, as Material 3 has them
            NavigationBar(containerColor = MaterialTheme.colorScheme.surface, tonalElevation = 0.dp) {
                listOf(
                    Triple(R.string.downloads, Icons.Filled.Download, Icons.Outlined.Download),
                    Triple(R.string.shows, Icons.Filled.Search, Icons.Outlined.Search),
                    Triple(R.string.missing, Icons.Filled.Tv, Icons.Outlined.Tv),
                ).forEachIndexed { i, (title, filled, outlined) ->
                    NavigationBarItem(
                        // (a show opened from a tab: still that tab's)
                        selected = tab == i,
                        onClick = { tab = i; opened = null },
                        icon = {
                            // (Missing: how many new episodes not looked at yet, as the ↗'s badge)
                            if (i == 2 && unseen.isNotEmpty() && tab != 2) BadgedBox(badge = { Badge { Text(unseen.size.toString()) } }) {
                                Icon(if (tab == i) filled else outlined, null)
                            } else Icon(if (tab == i) filled else outlined, null)
                        },
                        label = { Text(stringResource(title)) },
                    )
                }
            }
        },
    ) { pad ->
        Box(Modifier.padding(pad).fillMaxSize()) {
            val show = opened
            when {
                show != null -> ShowScreen(pc, show.first, show.second, snackbar) { sent ->
                    opened = null
                    if (sent != null) {
                        tab = 0
                        scope.launch { snackbar.showSnackbar(sent) }
                    }
                }
                tab == 0 -> DownloadsScreen(pc, jobs) { opened = it to emptySet() }
                tab == 1 -> SearchScreen(pc) { opened = it to emptySet() }
                else -> MissingScreen(pc) { s, seasons -> opened = s to seasons }
            }
        }
    }
    if (asking) {
        AlertDialog(
            onDismissRequest = { asking = false },
            title = { Text(stringResource(R.string.paired_with, pc.name)) },
            text = { Text(stringResource(R.string.unpair_text, pc.name)) },
            confirmButton = { TextButton({ asking = false; unpair() }) { Text(stringResource(R.string.unpair)) } },
            dismissButton = { TextButton({ asking = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
