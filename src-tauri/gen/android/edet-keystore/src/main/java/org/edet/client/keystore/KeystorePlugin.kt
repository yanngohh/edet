// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT
//
// edet: the Tauri command boundary over `DeviceKeyStore`.
//
// Everything about custody is in that class, deliberately: it takes a plain
// `Context` and no Tauri types, so the instrumented test drives the real
// wrapping and the real file on a real device without an Activity or an IPC
// bridge. This file is the adapter — the same shape as the desktop
// `keychain_get_device_key` / `keychain_set_device_key` commands
// (src-tauri/src/lib.rs), so `ui/wallet/src/common/vault.ts` needs one branch and not
// a new call convention: a hex-encoded 32-byte device key in, the same hex
// string back out, `null` when this device holds none.

package org.edet.client.keystore

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONObject

@InvokeArg
class SetDeviceKeyArgs {
    lateinit var hex: String
}

@InvokeArg
class ConfirmCredentialArgs {
    lateinit var title: String
    lateinit var subtitle: String
}

@TauriPlugin
class KeystorePlugin(private val activity: Activity) : Plugin(activity) {
    // Built per call rather than held: a Keystore that was transiently
    // unavailable at plugin-load time must not make every later call
    // permanently unusable for the lifetime of the process.
    private fun store() = DeviceKeyStore(activity.applicationContext)

    @Command
    fun getDeviceKey(invoke: Invoke) {
        try {
            val ret = JSObject()
            // JSONObject.NULL (not Kotlin null) so the key round-trips as a
            // literal JSON `null` rather than being dropped from the object
            // entirely (org.json's `put` removes the key on a plain null).
            ret.put("hex", store().get() ?: JSONObject.NULL)
            invoke.resolve(ret)
        } catch (e: UnwrapFailed) {
            // **Distinct from every other failure, and the message says so.**
            // A blob this device cannot open means the phone was restored or
            // reset: the member needs their recovery phrase, not a fallback to
            // browser storage. `vault.ts` reads the `unwrap-failed:` prefix.
            invoke.reject(e.message)
        } catch (e: Exception) {
            // Keystore unavailable, an API level without the expected
            // primitives: fail closed here so the Rust side's
            // `Result<_, String>` carries the error back to `vault.ts`, which
            // falls back to browser storage and says so loudly.
            invoke.reject(e.message ?: "keystore get failed")
        }
    }

    /**
     * **A fresh proof that the member is holding the phone**, asked by the
     * client before an act that outlives the session: exporting every key,
     * changing or removing the vault passphrase, replacing a held key,
     * moving to another chain (`ui/wallet/src/lib/reauth.ts`). An open vault
     * is open to whoever picks the phone up; this asks the screen lock again.
     *
     * The FRAMEWORK `BiometricPrompt`, not androidx's: it needs no new
     * dependency and no `FragmentActivity`. The device credential is allowed
     * beside a strong biometric, so a phone with only a PIN can answer too.
     * It needs API 29 for that (`setDeviceCredentialAllowed`, replaced by
     * `setAllowedAuthenticators` from 30); below it, and on a phone with no
     * screen lock, the answer is `unavailable:`, and the client asks for a
     * confirmation of its own and says what that is worth. A cancel or an
     * error is a rejection with any other message: not confirmed.
     */
    @Command
    fun confirmDeviceCredential(invoke: Invoke) {
        val args = try {
            invoke.parseArgs(ConfirmCredentialArgs::class.java)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "confirmDeviceCredential needs a title and a subtitle")
            return
        }
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            invoke.reject("unavailable: confirming the device credential needs Android 10")
            return
        }
        val keyguard = activity.getSystemService(Context.KEYGUARD_SERVICE) as KeyguardManager?
        if (keyguard == null || !keyguard.isDeviceSecure) {
            invoke.reject("unavailable: this device has no screen lock")
            return
        }
        activity.runOnUiThread {
            try {
                val builder = BiometricPrompt.Builder(activity)
                    .setTitle(args.title)
                    .setSubtitle(args.subtitle)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    builder.setAllowedAuthenticators(
                        BiometricManager.Authenticators.BIOMETRIC_STRONG or
                            BiometricManager.Authenticators.DEVICE_CREDENTIAL,
                    )
                } else {
                    @Suppress("DEPRECATION")
                    builder.setDeviceCredentialAllowed(true)
                }
                builder.build().authenticate(
                    CancellationSignal(),
                    activity.mainExecutor,
                    object : BiometricPrompt.AuthenticationCallback() {
                        override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult?) {
                            val ret = JSObject()
                            ret.put("confirmed", true)
                            invoke.resolve(ret)
                        }

                        // A biometric that did not match is not an answer: the
                        // prompt stays up and asks again (`onAuthenticationFailed`
                        // is left to the framework). An error ends it, a cancel
                        // or a lockout, and is not a confirmation.
                        override fun onAuthenticationError(errorCode: Int, errString: CharSequence?) {
                            invoke.reject("not-confirmed: ${errString ?: errorCode}")
                        }
                    },
                )
            } catch (e: Exception) {
                invoke.reject("unavailable: ${e.message ?: "the system prompt could not be shown"}")
            }
        }
    }

    @Command
    fun setDeviceKey(invoke: Invoke) {
        try {
            store().set(invoke.parseArgs(SetDeviceKeyArgs::class.java).hex)
            invoke.resolve()
        } catch (e: IllegalArgumentException) {
            invoke.reject(e.message ?: "device key must be 64 lowercase hex characters")
        } catch (e: Exception) {
            invoke.reject(e.message ?: "keystore set failed")
        }
    }
}
