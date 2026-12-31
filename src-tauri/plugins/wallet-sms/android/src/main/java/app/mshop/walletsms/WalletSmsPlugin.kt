package app.mshop.walletsms

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONArray
import org.json.JSONObject

@InvokeArg
class SetOptInArgs { var enabled: Boolean? = null }

@InvokeArg
class DrainArgs { var sinceMs: Long? = null }

@InvokeArg
class AckArgs { var identity: String? = null }

/**
 * Opt-in wallet/bank SMS reader (`0073`).
 *
 * Nothing is read or queued until the owner enables the link in the app
 * (`setSmsOptIn`) and grants READ_SMS/RECEIVE_SMS. Only the three
 * allowlisted senders are ever returned or queued; every other message
 * is dropped here, on the phone. Parsing happens in the frontend and
 * the raw body never leaves the handset.
 *
 * Queued raw SMS (receiver path, app closed) is stored only as
 * AES-256-GCM ciphertext under an Android Keystore key — never plaintext
 * in SharedPreferences. Inbox and receiver copies of the same message
 * dedupe locally by message identity (SHA-256, same formula the
 * frontend uses). Opting out clears the queue, the seen identities and
 * the Keystore key.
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
    val enabled = args.enabled == true
    if (enabled) {
      prefs().edit().putBoolean(KEY_OPT_IN, true).apply()
    } else {
      // Opt-out clears everything queued/seen and destroys the key, so
      // no raw SMS remains on the handset from this link.
      prefs().edit()
        .putBoolean(KEY_OPT_IN, false)
        .remove(KEY_QUEUE_ENC)
        .remove(KEY_QUEUE)
        .remove(KEY_SEEN)
        .apply()
      deleteKey()
    }
    invoke.resolve(status())
  }

  @Command
  fun drainWalletSms(invoke: Invoke) {
    if (!prefs().getBoolean(KEY_OPT_IN, false) || !granted()) {
      invoke.reject("SMS_NOT_ENABLED")
      return
    }
    val since = invoke.parseArgs(DrainArgs::class.java).sinceMs ?: 0L
    val seen = loadSeen(prefs())
    val delivered = mutableSetOf<String>()
    val out = JSArray()
    fun offer(sender: String, body: String, dateMs: Long, subscriptionId: Long) {
      val identity = messageIdentity(sender, body, dateMs, subscriptionId)
      // Local dedupe by message identity: the same SMS arriving via the
      // background receiver AND the inbox (or drained twice) is handed
      // to the frontend once.
      if (identity in delivered || identity in seen) return
      delivered.add(identity)
      // Not marked seen here: the frontend acks each identity only after
      // the draft is durably saved in the outbox, so a crash or a failed
      // save redelivers instead of losing the message (Arena P2).
      out.put(
        JSObject()
          .put("identity", identity)
          .put("sender", sender)
          .put("body", body)
          .put("dateMs", dateMs)
          .put("subscriptionId", subscriptionId),
      )
    }
    // Queued (encrypted) receiver copies first: they were marked seen
    // when queued, so the inbox copy below is the duplicate to skip.
    val queued = loadQueue(activity)
    val queuedIdentities = mutableSetOf<String>()
    for (i in 0 until queued.length()) {
      val m = queued.getJSONObject(i)
      val sender = m.optString("sender")
      val body = m.optString("body")
      val dateMs = m.optLong("dateMs")
      val sub = m.optLong("subscriptionId", -1L)
      queuedIdentities.add(messageIdentity(sender, body, dateMs, sub))
      offer(sender, body, dateMs, sub)
    }
    // Clean queue copies already acked (crash between seen-save and
    // queue removal in ack): they must not linger or be redelivered.
    if (queuedIdentities.any { it in seen }) {
      val kept = JSONArray()
      for (i in 0 until queued.length()) {
        val m = queued.getJSONObject(i)
        val queuedIdentity = messageIdentity(
          m.optString("sender"), m.optString("body"),
          m.optLong("dateMs"), m.optLong("subscriptionId", -1L),
        )
        if (queuedIdentity !in seen) kept.put(m)
      }
      if (kept.length() == 0) clearQueue(activity) else saveQueue(activity, kept)
    }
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
        val body = it.getString(1) ?: ""
        val dateMs = it.getLong(2)
        val sub = if (it.isNull(3)) -1L else it.getLong(3)
        val identity = messageIdentity(sender, body, dateMs, sub)
        if (identity in queuedIdentities) continue
        if (identity in seen) continue
        offer(sender, body, dateMs, sub)
        count++
      }
    }
    invoke.resolve(JSObject().put("messages", out))
  }

  /** Frontend saved (or deliberately discarded) this message: now it may
   * be marked seen and dropped from the encrypted queue. */
  @Command
  fun ackWalletSms(invoke: Invoke) {
    val identity = invoke.parseArgs(AckArgs::class.java).identity?.trim().orEmpty()
    if (!identity.matches(Regex("[0-9a-f]{64}"))) {
      invoke.reject("SMS_IDENTITY_INVALID")
      return
    }
    val seen = loadSeen(prefs())
    seen.add(identity)
    saveSeen(prefs(), seen)
    val queue = loadQueue(activity)
    val kept = JSONArray()
    for (i in 0 until queue.length()) {
      val m = queue.getJSONObject(i)
      val queuedIdentity = messageIdentity(
        m.optString("sender"), m.optString("body"),
        m.optLong("dateMs"), m.optLong("subscriptionId", -1L),
      )
      if (queuedIdentity != identity) kept.put(m)
    }
    if (kept.length() == 0) clearQueue(activity) else saveQueue(activity, kept)
    invoke.resolve(status())
  }

  companion object {
    const val PREFS = "wallet_sms_link"
    const val KEY_OPT_IN = "opted_in"
    const val KEY_QUEUE = "queue" // legacy plaintext, migrated then removed
    const val KEY_QUEUE_ENC = "queue_enc"
    const val KEY_SEEN = "seen_identities"
    private const val KEY_ALIAS = "mshop_wallet_sms_queue"
    val SENDERS = setOf("vf-cash", "et money", "qnb egypt")
    fun isAllowlisted(sender: String): Boolean = sender.trim().lowercase() in SENDERS

    private fun canonicalSender(sender: String): String =
      when (sender.trim().lowercase()) {
        "vf-cash" -> "VF-Cash"
        "et money" -> "et money"
        "qnb egypt" -> "QNB EGYPT"
        else -> sender.trim()
      }

    /** Same identity formula as the frontend (`walletSmsIdentity`). */
    fun messageIdentity(sender: String, body: String, dateMs: Long, subscriptionId: Long): String {
      val accountKey =
        if (subscriptionId >= 0) "${canonicalSender(sender)}:sim$subscriptionId"
        else "${canonicalSender(sender)}:main"
      val material = "${sender.trim().lowercase()}|$dateMs|$accountKey|$body"
      return MessageDigest.getInstance("SHA-256")
        .digest(material.toByteArray(Charsets.UTF_8))
        .joinToString("") { "%02x".format(it) }
    }

    private fun loadSeen(prefs: android.content.SharedPreferences): MutableSet<String> {
      val raw = JSONArray(prefs.getString(KEY_SEEN, "[]"))
      val seen = mutableSetOf<String>()
      for (i in 0 until raw.length()) seen.add(raw.optString(i))
      return seen
    }

    private fun saveSeen(prefs: android.content.SharedPreferences, seen: Set<String>) {
      val capped = seen.toList().takeLast(1000)
      prefs.edit().putString(KEY_SEEN, JSONArray(capped).toString()).apply()
    }

    private fun key(): SecretKey {
      val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
      (store.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }
      val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
      generator.init(
        KeyGenParameterSpec.Builder(
          KEY_ALIAS,
          KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
          .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
          .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
          .setKeySize(256)
          .build(),
      )
      return generator.generateKey()
    }

    private fun deleteKey() {
      try {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        if (store.containsAlias(KEY_ALIAS)) store.deleteEntry(KEY_ALIAS)
      } catch (_: Exception) {
        // Best effort: the ciphertext is already removed from prefs.
      }
    }

    private fun encryptQueue(plain: String): String {
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.ENCRYPT_MODE, key())
      val iv = cipher.iv
      val data = cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
      return Base64.encodeToString(iv, Base64.NO_WRAP) + ":" +
        Base64.encodeToString(data, Base64.NO_WRAP)
    }

    private fun decryptQueue(stored: String): String? = try {
      val (ivB64, dataB64) = stored.split(":", limit = 2)
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(
        Cipher.DECRYPT_MODE,
        key(),
        GCMParameterSpec(128, Base64.decode(ivB64, Base64.NO_WRAP)),
      )
      String(cipher.doFinal(Base64.decode(dataB64, Base64.NO_WRAP)), Charsets.UTF_8)
    } catch (_: Exception) {
      null
    }

    /** Decrypted queue; a legacy plaintext queue is migrated on read. */
    fun loadQueue(context: Context): JSONArray {
      val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
      val enc = prefs.getString(KEY_QUEUE_ENC, null)
      if (enc != null) {
        return decryptQueue(enc)?.let { JSONArray(it) } ?: JSONArray()
      }
      val legacy = prefs.getString(KEY_QUEUE, null)
      if (legacy != null) {
        val queue = JSONArray(legacy)
        saveQueue(context, queue)
        prefs.edit().remove(KEY_QUEUE).apply()
        return queue
      }
      return JSONArray()
    }

    private fun saveQueue(context: Context, queue: JSONArray) {
      val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
      prefs.edit()
        .putString(KEY_QUEUE_ENC, encryptQueue(queue.toString()))
        .remove(KEY_QUEUE)
        .apply()
    }

    private fun clearQueue(context: Context) {
      val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
      prefs.edit().remove(KEY_QUEUE_ENC).remove(KEY_QUEUE).apply()
    }

    /** Queue one allowlisted message (receiver path), capped, deduped. */
    fun queue(context: Context, sender: String, body: String, dateMs: Long, subscriptionId: Long) {
      val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
      if (!prefs.getBoolean(KEY_OPT_IN, false)) return
      if (!isAllowlisted(sender)) return
      val identity = messageIdentity(sender, body, dateMs, subscriptionId)
      val seen = loadSeen(prefs)
      if (identity in seen) return
      val queue = loadQueue(context)
      for (i in 0 until queue.length()) {
        val m = queue.getJSONObject(i)
        if (messageIdentity(
            m.optString("sender"), m.optString("body"),
            m.optLong("dateMs"), m.optLong("subscriptionId", -1L),
          ) == identity
        ) return
      }
      queue.put(
        JSONObject()
          .put("sender", sender)
          .put("body", body)
          .put("dateMs", dateMs)
          .put("subscriptionId", subscriptionId),
      )
      while (queue.length() > 200) queue.remove(0)
      // Seen is ack-only; queueing alone must not suppress redelivery.
      saveQueue(context, queue)
    }
  }
}
