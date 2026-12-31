package app.mshop.biometricapproval

import android.app.Activity
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.Signature
import java.security.spec.ECGenParameterSpec

@InvokeArg
class SignChallengeArgs {
  var title: String? = null
  var subtitle: String? = null
  var challenge: String? = null
}

/**
 * The approver key and the system fingerprint/face prompt (`0071`,
 * ADR-062).
 *
 * The approval signature is made by an EC P-256 private key that lives in
 * the Android Keystore under a fixed alias and never leaves it:
 *
 * - `PURPOSE_SIGN` + `DIGEST_SHA256`, so it can only ever produce
 *   SHA256withECDSA signatures;
 * - `setUserAuthenticationRequired(true)` with **no** validity duration,
 *   so every single use needs a fresh biometric authentication, bound to
 *   that use through `BiometricPrompt.CryptoObject`;
 * - `setInvalidatedByBiometricEnrollment(true)`, so enrolling a new
 *   finger/face permanently invalidates the key — the phone must then
 *   register a fresh key and the owner must designate it again with the
 *   PIN on the PC.
 *
 * `BIOMETRIC_STRONG` only (was `BIOMETRIC_WEAK` in `0070`): a CryptoObject
 * signature demands a strong biometric, and a weak face unlock must not
 * be able to approve money movement. A phone with no strong biometric
 * answers `BIOMETRIC_UNAVAILABLE` and the PIN on the PC — always on
 * screen, always the fallback — stands alone. `DEVICE_CREDENTIAL` is
 * deliberately not allowed either: typing the phone PIN in front of the
 * counter is what this feature exists to avoid.
 *
 * Commands:
 * - `ensureApproverKey` → `{publicKey, fingerprint, changed}`: generate
 *   the key if absent; if enrollment change invalidated it, regenerate
 *   and report `changed: true` so the app re-registers (which clears the
 *   designation PC-side until the owner re-designates with the PIN).
 *   No prompt: exporting a public key proves nothing and needs no finger.
 * - `signChallenge {title, subtitle, challenge}` → `{signature}`: shows
 *   the prompt with the signature as its CryptoObject; only on success
 *   is the challenge signed. There is no other path to a signature.
 *
 * Rejections carry stable codes the frontend turns into Arabic:
 * BIOMETRIC_CANCELLED, BIOMETRIC_UNAVAILABLE, BIOMETRIC_FAILED,
 * BIOMETRIC_KEY_INVALIDATED. A single unrecognised finger is not an
 * error: the system prompt stays up and lets the owner retry.
 */
@TauriPlugin
class BiometricApprovalPlugin(private val activity: Activity) : Plugin(activity) {

  private companion object {
    const val KEY_ALIAS = "mshop_biometric_approver_v1"
    const val KEYSTORE = "AndroidKeyStore"
    const val SIGNATURE_ALGORITHM = "SHA256withECDSA"
  }

  @Command
  fun ensureApproverKey(invoke: Invoke) {
    if (!strongBiometricAvailable()) {
      invoke.reject(unavailableCode(), unavailableCode())
      return
    }
    try {
      val (publicKeyDer, changed) = ensureKey()
      val response = JSObject()
      response.put("publicKey", Base64.encodeToString(publicKeyDer, Base64.NO_WRAP))
      response.put("fingerprint", fingerprintHex(publicKeyDer))
      response.put("changed", changed)
      invoke.resolve(response)
    } catch (e: Exception) {
      invoke.reject("BIOMETRIC_FAILED", "BIOMETRIC_FAILED")
    }
  }

  @Command
  fun signChallenge(invoke: Invoke) {
    val args = try {
      invoke.parseArgs(SignChallengeArgs::class.java)
    } catch (e: Exception) {
      SignChallengeArgs()
    }
    val challenge = args.challenge?.takeIf { it.isNotBlank() }
    if (challenge == null) {
      invoke.reject("BIOMETRIC_FAILED", "BIOMETRIC_FAILED")
      return
    }
    val fragmentActivity = activity as? FragmentActivity
    if (fragmentActivity == null || !strongBiometricAvailable()) {
      invoke.reject(unavailableCode(), unavailableCode())
      return
    }
    val signature = try {
      val privateKey = existingPrivateKey()
      if (privateKey == null) {
        // No key (never registered, or invalidated and already dropped):
        // the app must re-run ensureApproverKey + registration, and the
        // owner re-designates on the PC. Nothing signs meanwhile.
        invoke.reject("BIOMETRIC_KEY_INVALIDATED", "BIOMETRIC_KEY_INVALIDATED")
        return
      }
      Signature.getInstance(SIGNATURE_ALGORITHM).apply { initSign(privateKey) }
    } catch (e: KeyPermanentlyInvalidatedException) {
      invoke.reject("BIOMETRIC_KEY_INVALIDATED", "BIOMETRIC_KEY_INVALIDATED")
      return
    } catch (e: Exception) {
      invoke.reject("BIOMETRIC_FAILED", "BIOMETRIC_FAILED")
      return
    }

    activity.runOnUiThread {
      val prompt = BiometricPrompt(
        fragmentActivity,
        ContextCompat.getMainExecutor(activity),
        object : BiometricPrompt.AuthenticationCallback() {
          override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
            try {
              val unlocked = result.cryptoObject?.signature
              if (unlocked == null) {
                invoke.reject("BIOMETRIC_FAILED", "BIOMETRIC_FAILED")
                return
              }
              unlocked.update(challenge.toByteArray(Charsets.UTF_8))
              val signed = unlocked.sign()
              val response = JSObject()
              response.put("signature", Base64.encodeToString(signed, Base64.NO_WRAP))
              invoke.resolve(response)
            } catch (e: KeyPermanentlyInvalidatedException) {
              invoke.reject("BIOMETRIC_KEY_INVALIDATED", "BIOMETRIC_KEY_INVALIDATED")
            } catch (e: Exception) {
              invoke.reject("BIOMETRIC_FAILED", "BIOMETRIC_FAILED")
            }
          }

          override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
            val code = when (errorCode) {
              BiometricPrompt.ERROR_NEGATIVE_BUTTON,
              BiometricPrompt.ERROR_USER_CANCELED,
              BiometricPrompt.ERROR_CANCELED -> "BIOMETRIC_CANCELLED"
              BiometricPrompt.ERROR_HW_NOT_PRESENT,
              BiometricPrompt.ERROR_HW_UNAVAILABLE,
              BiometricPrompt.ERROR_NO_DEVICE_CREDENTIAL,
              BiometricPrompt.ERROR_SECURITY_UPDATE_REQUIRED -> "BIOMETRIC_UNAVAILABLE"
              BiometricPrompt.ERROR_NO_BIOMETRICS -> "BIOMETRIC_NO_ENROLLED"
              else -> "BIOMETRIC_FAILED:$errorCode"
            }
            invoke.reject(code, code)
          }

          override fun onAuthenticationFailed() {
            // One unrecognised attempt: the system prompt stays up for a
            // retry, so there is nothing to answer yet.
          }
        }
      )
      val info = BiometricPrompt.PromptInfo.Builder()
        .setTitle(args.title?.takeIf { it.isNotBlank() } ?: "موافقة المالك")
        .setSubtitle(args.subtitle?.takeIf { it.isNotBlank() })
        .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
        .setNegativeButtonText("إلغاء — الـ PIN على الكمبيوتر")
        .setConfirmationRequired(false)
        .build()
      // The CryptoObject is the binding: Android unlocks this exact
      // Signature object for this one authentication, and nothing else
      // in the app can obtain a signature from the key.
      prompt.authenticate(info, BiometricPrompt.CryptoObject(signature))
    }
  }

  private fun strongBiometricAvailable(): Boolean =
    strongBiometricState() == BiometricManager.BIOMETRIC_SUCCESS

  /** Raw canAuthenticate state, so «no finger enrolled» is told apart
   *  from «no sensor»: the fix differs (enrol in phone settings). */
  private fun strongBiometricState(): Int =
    BiometricManager.from(activity)
      .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG)

  private fun unavailableCode(): String =
    if (strongBiometricState() == BiometricManager.BIOMETRIC_ERROR_NONE_ENROLLED)
      "BIOMETRIC_NO_ENROLLED"
    else "BIOMETRIC_UNAVAILABLE"

  private fun keyStore(): KeyStore =
    KeyStore.getInstance(KEYSTORE).apply { load(null) }

  private fun existingPrivateKey(): PrivateKey? {
    val entry = keyStore().getEntry(KEY_ALIAS, null) as? KeyStore.PrivateKeyEntry
    return entry?.privateKey
  }

  /**
   * The approver public key (SPKI DER) and whether it was just
   * regenerated after invalidation. An existing key is probed with
   * `initSign`: that succeeds without authentication for a usable
   * per-use key, and throws `KeyPermanentlyInvalidatedException` when a
   * new biometric enrollment killed it.
   */
  private fun ensureKey(): Pair<ByteArray, Boolean> {
    val store = keyStore()
    val entry = store.getEntry(KEY_ALIAS, null) as? KeyStore.PrivateKeyEntry
    if (entry != null) {
      try {
        Signature.getInstance(SIGNATURE_ALGORITHM).initSign(entry.privateKey)
        return Pair(entry.certificate.publicKey.encoded, false)
      } catch (e: KeyPermanentlyInvalidatedException) {
        store.deleteEntry(KEY_ALIAS)
        return Pair(generateKey(), true)
      }
    }
    return Pair(generateKey(), false)
  }

  private fun generateKey(): ByteArray {
    val builder = KeyGenParameterSpec.Builder(
      KEY_ALIAS,
      KeyProperties.PURPOSE_SIGN
    )
      .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
      .setDigests(KeyProperties.DIGEST_SHA256)
      .setUserAuthenticationRequired(true)
      // No setUserAuthenticationValidityDurationSeconds: per-use auth.
      .setInvalidatedByBiometricEnrollment(true)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      // API 30+: say explicitly that only a strong biometric unlocks the
      // key (the default already excludes the device credential when no
      // validity duration is set; this pins it against platform drift).
      builder.setUserAuthenticationParameters(
        0,
        KeyProperties.AUTH_BIOMETRIC_STRONG
      )
    }
    val generator = KeyPairGenerator.getInstance(
      KeyProperties.KEY_ALGORITHM_EC,
      KEYSTORE
    )
    generator.initialize(builder.build())
    return generator.generateKeyPair().public.encoded
  }

  private fun fingerprintHex(publicKeyDer: ByteArray): String {
    val digest = MessageDigest.getInstance("SHA-256").digest(publicKeyDer)
    return digest.joinToString("") { byte -> "%02x".format(byte) }
  }
}
