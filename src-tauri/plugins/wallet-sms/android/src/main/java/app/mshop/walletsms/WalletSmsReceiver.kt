package app.mshop.walletsms

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.provider.Telephony

/**
 * Queues allowlisted wallet/bank SMS while the app is closed, only when
 * the owner opted in. The queue is drained (and cleared) the next time
 * the companion screen runs; nothing is sent from here.
 */
class WalletSmsReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    if (intent.action != Telephony.Sms.Intents.SMS_RECEIVED_ACTION) return
    val subscriptionId =
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP_MR1) {
        intent.getIntExtra("subscription", -1).toLong()
      } else -1L
    val messages = Telephony.Sms.Intents.getMessagesFromIntent(intent) ?: return
    val bySender = messages.groupBy { it.originatingAddress ?: "" }
    for ((sender, parts) in bySender) {
      val body = parts.joinToString("") { it.messageBody ?: "" }
      val dateMs = parts.firstOrNull()?.timestampMillis ?: System.currentTimeMillis()
      WalletSmsPlugin.queue(context, sender, body, dateMs, subscriptionId)
    }
  }
}
