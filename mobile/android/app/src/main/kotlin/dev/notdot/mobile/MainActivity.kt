package dev.notdot.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

import android.Manifest
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.focused
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.notdot_mobile_core.MobileException
import uniffi.notdot_mobile_core.PairResult
import uniffi.notdot_mobile_core.LinkRoute
import uniffi.notdot_mobile_core.PhoneHistoryTurn
import uniffi.notdot_mobile_core.PhoneTaskStatus
import uniffi.notdot_mobile_core.PhoneLink
import uniffi.notdot_mobile_core.SessionEvent

/**
 * Voice-only home: orb, one status line and Tap to talk (the default way to
 * speak to the paired computer). Hands-free wake listening is a separate,
 * opt-in experiment. Text only in setup.
 */
class MainActivity : ComponentActivity() {
    private var foreground by mutableStateOf(false)
    private var pendingConversation = false
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java) }
    private val networkChanges = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            lifecycleScope.launch { NotdotState.link?.networkChanged() }
        }
    }

    private val microphone = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { granted ->
        if (granted[Manifest.permission.RECORD_AUDIO] == true) VoiceSessionService.start(this)
        else NotdotState.setStatus("Microphone access is off. Turn it on in Settings to talk hands-free.")
    }

    private val talkMicrophone = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) talk(pendingConversation)
        else NotdotState.setStatus("Microphone access is off. Turn it on in Settings to talk.")
        pendingConversation = false
    }

    private val notification = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        VoiceSessionService.start(this)
    }
    private fun openPermissions() {
        startActivity(android.content.Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            android.net.Uri.parse("package:$packageName")))
    }
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Debug-only: a scripted sensitive-actions backend for UI tests.
        val scenario = if (BuildConfig.DEBUG) intent.getStringExtra("notdotSensitiveScenario") else null
        restoreLink()
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                Home(::talk, ::startHandsFree, ::openPermissions, ::taskStatus, ::refreshOrbHue,
                    ::phoneHistory, ::phoneNotes, ::openTaskChat, scenario, foreground)
            }
        }
    }

    private suspend fun taskStatus(): PhoneTaskStatus? =
        try { readComputer { it.readTaskStatus() } }
        catch (_: MobileException) { null }

    private suspend fun refreshOrbHue() {
        val link = NotdotState.link ?: return
        val hue = try {
            readComputer { it.readOrbHue() } ?: return
        } catch (_: MobileException) {
            return
        }
        if (NotdotState.link !== link || hue == NotdotState.orbHue.value) return
        withContext(Dispatchers.IO) {
            synchronized(NotdotState) {
                if (NotdotState.link === link) {
                    runCatching { IdentityStore.standard(this@MainActivity).saveOrbHue(hue) }
                }
            }
        }
        if (NotdotState.link === link) NotdotState.orbHue.value = hue
    }

    private suspend fun openTaskChat(key: String) = readComputer { it.openTaskChat(key) }

    private suspend fun phoneHistory() = readComputer { it.readPhoneHistory() }
    private suspend fun phoneNotes() = readComputer { it.listNotes() }

    private suspend fun <T> readComputer(action: suspend (PhoneLink) -> T): T {
        val link = NotdotState.link ?: throw MobileException.Offline("Link this phone first.")
        if (!NotdotState.linked) throw MobileException.Offline("Link this phone first.")
        if (NotdotState.computerStatus.value != ComputerStatus.ONLINE) {
            NotdotState.computerStatus.value = ComputerStatus.RECONNECTING
        }
        return try {
            val value = action(link)
            if (NotdotState.link !== link) throw MobileException.Offline("The linked computer changed.")
            NotdotState.computerStatus.value = ComputerStatus.ONLINE
            value
        } catch (error: MobileException) {
            val removed = error is MobileException.Unpaired ||
                error is MobileException.Offline && link.pairedRecord() == null
            if (removed) {
                withContext(Dispatchers.IO) {
                    synchronized(NotdotState) {
                        if (NotdotState.link === link) {
                            IdentityStore.standard(this@MainActivity).clear()
                            StepUpKeys.clear(this@MainActivity)
                            NotdotState.link = PhoneLink()
                            NotdotState.linked = false
                            NotdotState.computerStatus.value = ComputerStatus.REMOVED
                            NotdotState.setStatus("Link this phone again to talk.")
                        }
                    }
                }
                throw error
            }
            if (NotdotState.link === link) {
                NotdotState.computerStatus.value = if (error is MobileException.Offline) {
                    ComputerStatus.OFFLINE
                } else if (link.route() != LinkRoute.DISCONNECTED) {
                    ComputerStatus.ONLINE
                } else ComputerStatus.OFFLINE
            }
            throw error
        }
    }

    /** The paired computer, for voice turns, from launch (Keystore-sealed; off the main thread). */
    private fun restoreLink() {
        if (NotdotState.link != null) return
        val store = IdentityStore.standard(this)
        kotlin.concurrent.thread(name = "notdot-link-restore") {
            val restored = runCatching { store.restoreLink() }.getOrNull() ?: return@thread
            val paired = runCatching { kotlinx.coroutines.runBlocking { restored.pairedRecord() } != null }.getOrDefault(false)
            synchronized(NotdotState) {
                if (NotdotState.link == null) {
                    NotdotState.link = restored
                    if (paired) {
                        NotdotState.orbHue.value = runCatching { store.orbHue() }.getOrNull()
                        NotdotState.computerStatus.value = ComputerStatus.RECONNECTING
                    }
                    NotdotState.linked = paired
                    NotdotState.setStatus(NotdotState.idleText())
                }
            }
        }
    }

    /**
     * Tap to talk (user action, app visible). While hands-free is running,
     * a tap starts a request there instead (one microphone owner).
     */
    private fun talk(conversation: Boolean) {
        if (NotdotState.silent) {
            NotdotState.setStatus("Silent test mode: microphone stays off")
            return
        }
        if (!permitted()) {
            pendingConversation = conversation
            talkMicrophone.launch(Manifest.permission.RECORD_AUDIO)
            return
        }
        if (NotdotState.effects.value.surface) {
            VoiceSessionService.talk(this)
            return
        }
        val tap = TalkPath.get()
        if (tap.state == TalkState.IDLE && !NotdotState.linked) {
            NotdotState.setStatus("Link this phone to your computer to talk.")
            return
        }
        if (!TalkPath.tap(conversation)) NotdotState.setStatus("The microphone could not start. Please try again.")
    }

    override fun onStart() {
        super.onStart()
        foreground = true
        connectivity.registerDefaultNetworkCallback(networkChanges)
        NotdotState.handle(SessionEvent.AppVisible, permitted())
        // Debug-only unattended test hook: start a session from the visible
        // activity (RECORD_AUDIO must already be granted, e.g. `pm grant`).
        if (BuildConfig.DEBUG && intent.getBooleanExtra("notdotAutoStart", false) && permitted()) {
            intent.removeExtra("notdotAutoStart")
            startHandsFree()
        }
    }

    override fun onPause() {
        TalkPath.hidden()
        super.onPause()
    }

    override fun onStop() {
        foreground = false
        connectivity.unregisterNetworkCallback(networkChanges)
        NotdotState.handle(SessionEvent.AppHidden, permitted())
        super.onStop()
    }

    private fun permitted() = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** User action, app visible: allowed to start a microphone service. */
    private fun startHandsFree() {
        if (NotdotState.silent) {
            NotdotState.setStatus("Silent test mode: microphone stays off")
            return
        }
        TalkPath.hidden()
        if (permitted()) {
            if (android.os.Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
                notification.launch(Manifest.permission.POST_NOTIFICATIONS)
            else VoiceSessionService.start(this)
        } else {
            val permissions = if (android.os.Build.VERSION.SDK_INT >= 33)
                arrayOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
            else arrayOf(Manifest.permission.RECORD_AUDIO)
            microphone.launch(permissions)
        }
    }
}

private enum class PhoneTab(val label: String, val icon: Int) {
    TALK("Talk", R.drawable.ic_tab_talk),
    HISTORY("History", R.drawable.ic_tab_history),
    NOTES("Notes", R.drawable.ic_tab_notes),
    SETTINGS("Settings", R.drawable.ic_tab_settings),
}

@Composable
private fun Home(
    talk: (Boolean) -> Unit,
    start: () -> Unit,
    permissions: () -> Unit,
    taskStatus: suspend () -> PhoneTaskStatus?,
    refreshOrbHue: suspend () -> Unit,
    readHistory: suspend () -> List<PhoneHistoryTurn>,
    readNotes: suspend () -> List<String>,
    openTaskChat: suspend (String) -> Unit,
    scenario: String?,
    foreground: Boolean,
) {
    val effects by NotdotState.effects.collectAsState()
    val talking by TalkPath.state.collectAsState()
    val conversation by TalkPath.conversation.collectAsState()
    val paired by NotdotState.paired.collectAsState()
    val status by NotdotState.status.collectAsState()
    val orb by NotdotState.orb.collectAsState()
    val orbHue by NotdotState.orbHue.collectAsState()
    val computerStatus by NotdotState.computerStatus.collectAsState()
    var tab by rememberSaveable { mutableStateOf(if (scenario != null) PhoneTab.SETTINGS else PhoneTab.TALK) }
    val settings = tab == PhoneTab.SETTINGS
    val talkTab = tab == PhoneTab.TALK
    var linking by rememberSaveable { mutableStateOf(scenario != null) }
    var task by remember { mutableStateOf<PhoneTaskStatus?>(null) }
    var taskChecked by remember { mutableStateOf<Long?>(null) }
    var taskRefreshFailed by remember { mutableStateOf(false) }
    var showingTasks by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(paired, linking) {
        if (!paired || linking) {
            task = null
            taskChecked = null
            taskRefreshFailed = false
            showingTasks = false
        }
    }
    val context = LocalContext.current
    val preferences = remember(context) { context.getSharedPreferences("appearance", android.content.Context.MODE_PRIVATE) }
    var reduceMotion by remember { mutableStateOf(preferences.getBoolean("reduce_motion", false)) }
    var interruptReplies by remember { mutableStateOf(preferences.getBoolean("interrupt_replies", false)) }
    val allowInterruption = interruptReplies && foreground && paired && talkTab && !linking && !effects.surface
    LaunchedEffect(allowInterruption, talking) {
        val permitted = androidx.core.content.ContextCompat.checkSelfPermission(
            context, android.Manifest.permission.RECORD_AUDIO,
        ) == android.content.pm.PackageManager.PERMISSION_GRANTED
        TalkPath.allowInterruption(allowInterruption && permitted)
    }
    val showTask = foreground && paired && talkTab && !linking && talking == TalkState.IDLE && !effects.surface && !conversation
    val refreshTasks = showTask || (foreground && paired && settings && !linking)
    LaunchedEffect(refreshTasks, talkTab) {
        if (!refreshTasks) return@LaunchedEffect
        do {
            val snapshot = taskStatus()
            taskRefreshFailed = snapshot == null
            if (snapshot != null) {
                task = snapshot
                taskChecked = System.currentTimeMillis()
            }
            if (talkTab) delay(10_000)
        } while (talkTab)
    }
    LaunchedEffect(showTask) {
        if (!showTask) return@LaunchedEffect
        while (true) {
            refreshOrbHue()
            delay(30_000)
        }
    }
    if (showingTasks && paired) {
        PhoneTasksSheet(task, taskChecked, computerStatus, taskRefreshFailed, openTaskChat, { showingTasks = false })
    }
    BackHandler(enabled = linking || !talkTab) {
        if (linking) linking = false else tab = PhoneTab.TALK
    }
    Scaffold(
        containerColor = Color(0xFF050A14),
        contentColor = MaterialTheme.colorScheme.onBackground,
        bottomBar = {
            NavigationBar {
                for (destination in PhoneTab.entries) {
                    NavigationBarItem(
                        selected = tab == destination,
                        onClick = {
                            if (talkTab && destination != PhoneTab.TALK) TalkPath.hidden()
                            tab = destination
                            linking = false
                        },
                        icon = { Icon(painterResource(destination.icon), contentDescription = null) },
                        label = { Text(destination.label) },
                    )
                }
            }
        },
    ) { insets ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(insets)) {
            val orbHeight = (maxHeight * 0.44f).coerceIn(140.dp, 320.dp)
            val scroll = key(tab, linking) { rememberScrollState() }
            Column(
                Modifier.fillMaxWidth().verticalScroll(scroll).padding(24.dp),
                horizontalAlignment = if (!talkTab || linking) Alignment.Start else Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                if (!linking && !settings) ConnectionPill(computerStatus)
                if (linking) {
                    TextButton({ linking = false }, Modifier.heightIn(min = 48.dp)) {
                        Text("Back to ${tab.label}")
                    }
                    Text("Linked computer", style = MaterialTheme.typography.headlineSmall)
                    Pairing(scenario, paired) {
                        NotdotState.setStatus("Connected. Tap to talk.")
                        NotdotState.computerStatus.value = ComputerStatus.ONLINE
                        if (!settings) linking = false
                    }
                } else if (settings) {
                    MobileSettings(
                        paired = paired,
                        linkedComputer = { linking = true },
                        standingInstruction = task?.standingInstruction,
                        permissions = permissions,
                        interruptReplies = interruptReplies,
                        setInterruptReplies = {
                            interruptReplies = it
                            preferences.edit().putBoolean("interrupt_replies", it).apply()
                        },
                        reduceMotion = reduceMotion,
                        setReduceMotion = {
                            reduceMotion = it
                            preferences.edit().putBoolean("reduce_motion", it).apply()
                        },
                    )
                } else if (!talkTab) {
                    if (tab == PhoneTab.HISTORY) {
                        PhoneLibrary("History", "Completed conversations from this phone.", "No conversations yet.",
                            paired, foreground, { linking = true }, readHistory) { turn ->
                            LibraryCard("You", turn.heard)
                            LibraryCard("notdot", turn.reply + if (turn.truncated) "…" else "")
                        }
                    } else {
                        PhoneLibrary("Notes", "Your notes and lists from your computer.", "No notes or lists yet.",
                            paired, foreground, { linking = true }, readNotes) { note ->
                            val lines = note.trimEnd().lines()
                            if (lines.size >= 2 && lines[1].isNotEmpty() && lines[1].all { it == '=' }) {
                                LibraryCard(lines.first(), lines.drop(2).joinToString("\n"))
                            } else LibraryCard("Note", note)
                        }
                    }
                } else {
                    val update = task.takeIf { showTask && !taskRefreshFailed && computerStatus == ComputerStatus.ONLINE }
                    Orb(
                        orb.copy(
                            hue = orbHue?.toDouble() ?: orb.hue,
                            task = update?.task ?: orb.task,
                            offline = computerStatus != ComputerStatus.ONLINE,
                            reducedMotion = reduceMotion || !android.animation.ValueAnimator.areAnimatorsEnabled(),
                        ),
                        Modifier.height(orbHeight).fillMaxWidth(),
                    )
                    update?.takeIf { it.heading.isNotEmpty() }?.let { statusUpdate ->
                        Card(onClick = { showingTasks = true }, modifier = Modifier.fillMaxWidth()) {
                            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(statusUpdate.heading, style = MaterialTheme.typography.titleSmall)
                                Text(statusUpdate.detail, style = MaterialTheme.typography.bodySmall, maxLines = 3)
                                Text("View tasks", style = MaterialTheme.typography.labelMedium)
                            }
                        }
                    }
                    if (showTask && update?.heading.isNullOrEmpty()) {
                        TextButton({ showingTasks = true }, Modifier.heightIn(min = 48.dp)) { Text("Tasks") }
                    }
                    val voiceStatus = when {
                        conversation && talking == TalkState.LISTENING -> "Listening · say ‘That’s all’ to end"
                        !paired -> "Link this phone to your computer to talk."
                        else -> status
                    }
                    if (voiceStatus != "Tap to talk") {
                        Text(voiceStatus, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite }, color = Color.White, style = MaterialTheme.typography.titleMedium)
                    }
                    Button({ if (paired) talk(false) else linking = true }, Modifier.heightIn(min = 56.dp).fillMaxWidth()) {
                        Text(
                            when (talking) {
                                TalkState.IDLE -> if (conversation) "End conversation" else if (paired) "Tap to talk" else "Link this phone"
                                TalkState.LISTENING -> "Listening · tap to stop"
                                TalkState.REPLYING -> "Stop"
                            },
                        )
                    }
                    if (paired && !effects.surface && !conversation && talking == TalkState.IDLE) {
                        OutlinedButton({ talk(true) }, Modifier.heightIn(min = 48.dp)) { Text("Start conversation") }
                    }
                    if (effects.surface) {
                        OutlinedButton({ VoiceSessionService.stop(context) }, Modifier.heightIn(min = 48.dp)) { Text("Stop hands-free") }
                    } else if (paired && !conversation && talking == TalkState.IDLE) {
                        OutlinedButton(start, Modifier.heightIn(min = 48.dp)) { Text("Start hands-free") }
                    }
                }
            }
        }
    }
}

@Composable
private fun ConnectionPill(status: ComputerStatus) {
    val tint = when (status) {
        ComputerStatus.ONLINE -> Color(0xFF9DEDC5)
        ComputerStatus.RECONNECTING -> Color(0xFFFFD794)
        ComputerStatus.REMOVED -> Color(0xFFFFB4B4)
        else -> Color(0xFFC2D1E0)
    }
    Row(
        Modifier.background(tint.copy(alpha = .14f), CircleShape)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
        horizontalArrangement = Arrangement.spacedBy(7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(7.dp).background(tint, CircleShape))
        Text(status.label, color = tint, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun LibraryCard(title: String, body: String) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            if (body.isNotBlank()) Text(body, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun <T> PhoneLibrary(
    title: String,
    subtitle: String,
    empty: String,
    paired: Boolean,
    foreground: Boolean,
    linkPhone: () -> Unit,
    read: suspend () -> List<T>,
    item: @Composable (T) -> Unit,
) {
    var entries by remember { mutableStateOf<List<T>?>(null) }
    var failed by remember { mutableStateOf(false) }
    var revision by remember { mutableStateOf(0) }
    LaunchedEffect(paired, foreground, revision) {
        entries = null
        failed = false
        if (!paired || !foreground) return@LaunchedEffect
        try { entries = read() }
        catch (_: MobileException) { failed = true }
    }
    Text(title, style = MaterialTheme.typography.headlineSmall)
    Text(subtitle)
    when {
        !paired -> OutlinedButton(linkPhone, Modifier.heightIn(min = 48.dp)) { Text("Link this phone") }
        failed -> {
            Text("Couldn't load ${title.lowercase()}. Try again when your computer is reachable.")
            OutlinedButton({ revision++ }, Modifier.heightIn(min = 48.dp)) { Text("Try again") }
        }
        entries == null -> Text("Loading…")
        entries.orEmpty().isEmpty() -> {
            Text(empty)
            OutlinedButton({ revision++ }, Modifier.heightIn(min = 48.dp)) { Text("Refresh") }
        }
        else -> {
            OutlinedButton({ revision++ }, Modifier.heightIn(min = 48.dp)) { Text("Refresh") }
            entries.orEmpty().forEach { item(it) }
        }
    }
}

@Composable
private fun MobileSettings(
    paired: Boolean,
    linkedComputer: () -> Unit,
    standingInstruction: String?,
    permissions: () -> Unit,
    interruptReplies: Boolean,
    setInterruptReplies: (Boolean) -> Unit,
    reduceMotion: Boolean,
    setReduceMotion: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    Text("Settings", style = MaterialTheme.typography.headlineSmall)
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(if (paired) "This phone is linked" else "Link your phone to talk", style = MaterialTheme.typography.titleMedium)
            OutlinedButton(linkedComputer, Modifier.heightIn(min = 48.dp)) { Text("Linked computer") }
        }
    }
    Text("Voice and wake", style = MaterialTheme.typography.titleMedium)
    Text("Change the reply voice in Settings on your linked computer.")
    Text("Hands-free is in beta. Start it on the Talk tab, then say “${NotdotState.wakePhrase}”. A notification lets you stop it in the background.")
    SettingsSwitch("Interrupt replies by voice", interruptReplies, setInterruptReplies)
    Text("While a reply is playing on the Talk screen, say “Stop” or start a correction with “Actually…”.")
    HorizontalDivider()
    Text("Appearance", style = MaterialTheme.typography.titleMedium)
    SettingsSwitch("Reduce orb motion", reduceMotion, setReduceMotion)
    HorizontalDivider()
    Text("Standing instruction", style = MaterialTheme.typography.titleMedium)
    Text(standingInstruction ?: "Say “Save my standing instruction” followed by what you want notdot to remember for conversations.")
    if (standingInstruction != null) Text("Say “Clear my standing instruction” to remove it.")
    Text("Permissions", style = MaterialTheme.typography.titleMedium)
    OutlinedButton(permissions, Modifier.heightIn(min = 48.dp)) { Text("App permissions") }
    if (BuildConfig.DEBUG && BuildConfig.PERSONAL_WAKE_LAB) {
        OutlinedButton(
            { context.startActivity(android.content.Intent(context, PersonalWakeActivity::class.java)) },
            Modifier.heightIn(min = 48.dp),
        ) { Text("Personal wake phrase (experiment)") }
    }
}

@Composable
private fun SettingsSwitch(label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    var hasFocus by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .onFocusChanged { hasFocus = it.isFocused }
            .clearAndSetSemantics {
                contentDescription = label
                role = Role.Switch
                focused = hasFocus
                toggleableState = ToggleableState(checked)
                onClick {
                    onCheckedChange(!checked)
                    true
                }
            }
            .toggleable(value = checked, role = Role.Switch, onValueChange = onCheckedChange),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = null)
    }
}

@Composable
private fun Pairing(scenario: String?, paired: Boolean, onConnected: () -> Unit) {
    val scope = rememberCoroutineScope()
    val context = androidx.compose.ui.platform.LocalContext.current
    // Identity and paired computer survive restarts (Keystore-sealed).
    val store = remember { IdentityStore.standard(context) }
    var link by remember { mutableStateOf(NotdotState.link ?: PhoneLink()) }
    LaunchedEffect(Unit) {
        val restored = withContext(Dispatchers.IO) { runCatching { store.restoreLink() }.getOrNull() }
        link = NotdotState.link ?: restored ?: link
    }
    var qr by remember { mutableStateOf("") }
    var message by remember { mutableStateOf("") }
    var showSensitive by remember { mutableStateOf(scenario != null) }
    val sensitive = remember {
        val backend: SensitiveActionsBackend = scenario?.let(::ScriptedSensitiveActions)
            ?: CoreSensitiveActions(context as android.app.Activity) { link }
        SensitiveActionsModel(backend) { detail ->
            // Removed at the computer: forget everything on this phone.
            withContext(Dispatchers.IO) {
                store.clear()
                StepUpKeys.clear(context)
            }
            link = PhoneLink()
            NotdotState.link = link
            NotdotState.linked = false
            message = detail
        }
    }
    var pairing by remember { mutableStateOf(false) }
    var showPaste by remember { mutableStateOf(false) }
    fun pair(invitation: String) {
        if (pairing) return
        pairing = true
        message = "Connecting to your computer…"
        scope.launch {
            message = try {
                // The identity is created (once) by this user action.
                val candidate = withContext(Dispatchers.IO) {
                    PhoneLink.restore(store.identityCreatingIfNeeded(), null)
                }
                val code = candidate.pair(invitation.trim(), "Android phone")
                message = "Waiting for approval on your computer. Compare this code: $code."
                when (val result = candidate.awaitApproval()) {
                    is PairResult.Approved -> {
                        withContext(Dispatchers.IO) { store.savePairedRecord(candidate.pairedRecord()) }
                        link = candidate
                        NotdotState.link = link
                        NotdotState.orbHue.value = null
                        NotdotState.linked = true
                        val route = link.connect(false)
                        if (route != LinkRoute.DISCONNECTED) onConnected()
                        "Linked ($route)"
                    }
                    PairResult.Denied -> "Pairing was declined on your computer. Scan a new QR code to try again."
                    is PairResult.Rejected -> result.reason
                }
            } catch (e: MobileException.Unpaired) {
                // Removed at the computer: forget everything on this phone.
                withContext(Dispatchers.IO) {
                    store.clear()
                    StepUpKeys.clear(context)
                }
                link = PhoneLink()
                NotdotState.link = link
                NotdotState.linked = false
                e.detail
            } catch (e: MobileException) {
                e.plain()
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (_: Exception) {
                "Couldn't save the link on this phone. Unlock your phone and try pairing again."
            } finally {
                pairing = false
            }
        }
    }
    val scanner = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let { invitation ->
            if (invitation.startsWith("notdot-pair:1:")) pair(invitation)
            else message = "That is not a notdot pairing QR code."
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button({
            scanner.launch(ScanOptions().apply {
                setCaptureActivity(PairingCaptureActivity::class.java)
                setOrientationLocked(false)
                setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                setPrompt("Fit the code on your computer inside the square")
                setBeepEnabled(false)
            })
        }, Modifier.heightIn(min = 48.dp), enabled = !pairing) { Text("Scan QR code") }
        if (showPaste) {
            OutlinedTextField(qr, { qr = it }, label = { Text("Paste pairing code") }, singleLine = true)
            OutlinedButton({ pair(qr) }, Modifier.heightIn(min = 48.dp), enabled = !pairing && qr.isNotBlank()) {
                Text("Link")
            }
        } else {
            OutlinedButton({ showPaste = true }, Modifier.heightIn(min = 48.dp)) { Text("Pair without a camera") }
        }
        Text(message.ifEmpty { if (paired) "Linked" else "Not linked" }, color = Color.White)
        OutlinedButton({ showSensitive = !showSensitive }, Modifier.heightIn(min = 48.dp)) { Text("Sensitive actions") }
        if (showSensitive) SensitiveActionsScreen(sensitive)
    }
}
