package app.mshop.biometricapproval

import android.app.Activity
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

@InvokeArg
class AuthenticateArgs {
  var title: String? = null
  var subtitle: String? = null
}

/**
 * The system fingerprint/face prompt for owner approval (0070, ADR-062).
 *
 * Biometric only: `BIOMETRIC_WEAK` admits fingerprint and face (strong
 * sensors included) and deliberately not `DEVICE_CREDENTIAL` — typing the
 * phone PIN in front of the counter is what this feature exists to avoid,
 * and the fallback is the PIN on the PC, which stays on screen throughout.
 * The negative button says so.
 *
 * Resolves only on success. Every other outcome rejects with a stable
 * code the frontend turns into Arabic: BIOMETRIC_CANCELLED (the owner
 * backed out or pressed the negative button), BIOMETRIC_UNAVAILABLE (no
 * sensor / nothing enrolled / not a FragmentActivity), BIOMETRIC_FAILED
 * (lockout or a hardware error). A single unrecognised finger is not an
 * error here: the system prompt stays up and lets the owner retry.
 */
@TauriPlugin
class BiometricApprovalPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun authenticate(invoke: Invoke) {
    val args = try {
      invoke.parseArgs(AuthenticateArgs::class.java)
    } catch (e: Exception) {
      AuthenticateArgs()
    }
    val fragmentActivity = activity as? FragmentActivity
    if (fragmentActivity == null) {
      invoke.reject("BIOMETRIC_UNAVAILABLE", "BIOMETRIC_UNAVAILABLE")
      return
    }
    val canAuthenticate = BiometricManager.from(activity)
      .canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_WEAK)
    if (canAuthenticate != BiometricManager.BIOMETRIC_SUCCESS) {
      invoke.reject("BIOMETRIC_UNAVAILABLE", "BIOMETRIC_UNAVAILABLE")
      return
    }

    activity.runOnUiThread {
      val prompt = BiometricPrompt(
        fragmentActivity,
        ContextCompat.getMainExecutor(activity),
        object : BiometricPrompt.AuthenticationCallback() {
          override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
            val response = JSObject()
            response.put("authenticated", true)
            invoke.resolve(response)
          }

          override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
            val code = when (errorCode) {
              BiometricPrompt.ERROR_NEGATIVE_BUTTON,
              BiometricPrompt.ERROR_USER_CANCELED,
              BiometricPrompt.ERROR_CANCELED -> "BIOMETRIC_CANCELLED"
              BiometricPrompt.ERROR_HW_NOT_PRESENT,
              BiometricPrompt.ERROR_HW_UNAVAILABLE,
              BiometricPrompt.ERROR_NO_BIOMETRICS,
              BiometricPrompt.ERROR_NO_DEVICE_CREDENTIAL,
              BiometricPrompt.ERROR_SECURITY_UPDATE_REQUIRED -> "BIOMETRIC_UNAVAILABLE"
              else -> "BIOMETRIC_FAILED"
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
        .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_WEAK)
        .setNegativeButtonText("إلغاء — الـ PIN على الكمبيوتر")
        .setConfirmationRequired(false)
        .build()
      prompt.authenticate(info)
    }
  }
}
