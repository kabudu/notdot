package dev.notdot.mobile

import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.notdot_mobile_core.MobileException
import uniffi.notdot_mobile_core.PhoneTaskStatus
import java.text.DateFormat
import java.util.Date

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PhoneTasksSheet(
    snapshot: PhoneTaskStatus?,
    checkedAt: Long?,
    status: ComputerStatus,
    refreshFailed: Boolean,
    openTaskChat: suspend (String) -> Unit,
    close: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val online = status == ComputerStatus.ONLINE
    val date = remember { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT) }
    var opening by remember { mutableStateOf(false) }
    var feedback by remember { mutableStateOf<Pair<String, String>?>(null) }
    ModalBottomSheet(
        onDismissRequest = close,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Tasks", style = MaterialTheme.typography.headlineSmall,
                modifier = Modifier.weight(1f).semantics { heading() })
            TextButton(close, Modifier.heightIn(min = 48.dp)) { Text("Close") }
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                if (!online || refreshFailed) {
                    Text(
                        if (online) "Task updates are unavailable. Trying again."
                        else "Waiting for your computer.",
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                if (snapshot == null && online && !refreshFailed) Text("Checking for tasks…")
                checkedAt?.let { Text("Last checked ${date.format(Date(it))}.") }
            }
            if (snapshot?.receipts.isNullOrEmpty() && snapshot != null) item { Text("No tasks to show.") }
            items(snapshot?.receipts.orEmpty(), key = { it.key }) { receipt ->
                Card(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(receipt.title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
                        Text(receipt.status, style = MaterialTheme.typography.labelLarge)
                        Text(receipt.detail)
                        Column {
                            if (receipt.openOnComputer && online && !refreshFailed) {
                                TextButton(onClick = {
                                    opening = true
                                    scope.launch {
                                        val message = try {
                                            openTaskChat(receipt.key)
                                            "Asked your computer to open this chat."
                                        } catch (_: MobileException) {
                                            "Couldn’t open the chat. Open it in Codex on your computer."
                                        } finally { opening = false }
                                        feedback = receipt.key to message
                                    }
                                }, enabled = !opening, modifier = Modifier.heightIn(min = 48.dp)) {
                                    Text("Open in Codex")
                                }
                            }
                            if (receipt.shareable) {
                                TextButton(onClick = {
                                    val share = Intent(Intent.ACTION_SEND).apply {
                                        type = "text/plain"
                                        putExtra(Intent.EXTRA_TEXT, "${receipt.title}\n${receipt.status}\n${receipt.detail}")
                                    }
                                    context.startActivity(Intent.createChooser(share, "Share task report"))
                                }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Share report") }
                            }
                        }
                        feedback?.takeIf { it.first == receipt.key }?.let {
                            Text(it.second, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                        }
                    }
                }
            }
            val checkins = snapshot?.checkins.orEmpty()
            if (checkins.isNotEmpty()) item {
                Text("Check-ins", style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
                Text("Say “Stop my task check-ins” to stop watching tasks.")
            }
            items(checkins) { entry ->
                Text(entry.message)
                entry.due?.let { Text(date.format(Date(it.toLong() * 1_000)), style = MaterialTheme.typography.bodySmall) }
            }
        }
    }
}
