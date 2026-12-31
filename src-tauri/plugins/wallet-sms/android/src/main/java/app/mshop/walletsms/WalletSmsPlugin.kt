package app.mshop.walletsms

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import org.json.JSONObject

@InvokeArg
class SetOptInArgs { var enabled: Boolean? = null }

@InvokeArg
class DrainArgs { var sinceMs: Long? = null }

/**
 * Opt-in wallet/bank SMS reader (`0073`).
 *
 * Nothing is read or queued until the owner enables the link in the app
 * (`setSmsOptIn`) and grants READ_SMS/RECEIVE_SMS. Only the three
 * allowlisted senders are ever returned or queued; every other message
 * is dropped here, on the phone. Parsing happens in the frontend and
 * the raw body never leaves the handset.
 */
@TauriPlugin
class WalletSmsPlugin(private val activity: Activity) : Plugin(activity) {

  private fun prefs() = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

  private fun granted(): Boolean =
    ContextCompat.checkSelfPermission(activity, Manifest.permission.READ_SMS) ==
      PackageManager.PERMISSION_GRANTED

  private fun status(): JSObject = JSObject()
    .put("granted", granted())
    .put("optedIn", prefs().getBoolean(KEY_OPT_IN, false))

  @Command
  fun smsStatus(invoke: Invoke) { invoke.resolve(status()) }

  @Command
  fun requestSmsPermission(invoke: Invoke) {
    ActivityCompat.requestPermissions(
      activity,
      arrayOf(Manifest.permission.READ_SMS, Manifest.permission.RECEIVE_SMS),
      7301,
    )
    invoke.resolve(status())
  }

  @Command
  fun setSmsOptIn(invoke: Invoke) {
    val args = invoke.parseArgs(SetOptInArgs::class.java)
    prefs().edit().putBoolean(KEY_OPT_IN, args.enabled == true).apply()
    invoke.resolve(status())
  }

  @Command
  fun drainWalletSms(invoke: Invoke) {
    if (!prefs().getBoolean(KEY_OPT_IN, false) || !granted()) {
      invoke.reject("SMS_NOT_ENABLED")
      return
    }
    val since = invoke.parseArgs(DrainArgs::class.java).sinceMs ?: 0L
    val out = JSArray()
    // Inbox since the watermark, allowlisted senders only.
    val uri = Uri.parse("content://sms/inbox")
    val cursor = activity.contentResolver.query(
      uri,
      arrayOf("address", "body", "date", "subscription_id"),
      "date > ?",
      arrayOf(since.toString()),
      "date ASC",
    )
    cursor?.use {
      var count = 0
      while (it.moveToNext() && count < 200) {
        val sender = it.getString(0) ?: continue
        if (!isAllowlisted(sender)) continue
        out.put(
          JSObject()
            .put("sender", sender)
            .put("body", it.getString(1) ?: "")
            .put("dateMs", it.getLong(2))
            .put("subscriptionId", if (it.isNull(3)) -1L else it.getLong(3)),
        )
        count++
      }
    }
    // Messages the background receiver queued while the app was closed.
    val queued = JSONArray(prefs().getString(KEY_QUEUE, "[]"))
    for (i in 0 until queued.length()) {
      val m = queued.getJSONObject(i)
      out.put(
        JSObject()
          .put("sender", m.optString("sender"))
          .put("body", m.optString("body"))
          .put("dateMs", m.optLong("dateMs"))
          .put("subscriptionId", m.optLong("subscriptionId", -1L)),
      )
    }
    prefs().edit().remove(KEY_QUEUE).apply()
    invoke.resolve(JSObject().put("messages", out))
  }

  companion object {
    const val PREFS = "wallet_sms_link"
    const val KEY_OPT_IN = "opted_in"
    const val KEY_QUEUE = "queue"
    val SENDERS = setOf("vf-cash", "et money", "qnb egypt")
    fun isAllowlisted(sender: String): Boolean = sender.trim().lowercase() in SENDERS

    /** Queue one allowlisted message (receiver path), capped. */
    fun queue(context: Context, sender: String, body: String, dateMs: Long, subscriptionId: Long) {
      val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
      if (!prefs.getBoolean(KEY_OPT_IN, false)) return
      if (!isAllowlisted(sender)) return
      val queue = JSONArray(prefs.getString(KEY_QUEUE, "[]"))
      queue.put(
        JSONObject()
          .put("sender", sender)
          .put("body", body)
          .put("dateMs", dateMs)
          .put("subscriptionId", subscriptionId),
      )
      while (queue.length() > 200) queue.remove(0)
      prefs.edit().putString(KEY_QUEUE, queue.toString()).apply()
    }
  }
}
