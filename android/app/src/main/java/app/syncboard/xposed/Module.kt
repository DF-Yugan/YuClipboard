package app.syncboard.xposed

import android.content.Context
import de.robv.android.xposed.IXposedHookLoadPackage
import de.robv.android.xposed.XC_MethodHook
import de.robv.android.xposed.XposedBridge
import de.robv.android.xposed.callbacks.XC_LoadPackage.LoadPackageParam
import java.io.File

/**
 * LSPosed entry point.
 *
 * - com.android.systemui: hosts the sync engine and clipboard/device proxy.
 * - android/system_server: captures notifications before they reach the app layer.
 * - com.android.providers.telephony: captures new inbox rows.
 *
 * The UI app is deliberately absent from this module's control flow.
 */
class Module : IXposedHookLoadPackage {
    override fun handleLoadPackage(lpparam: LoadPackageParam) {
        marker("loaded ${lpparam.packageName}/${lpparam.processName}")
        when (lpparam.packageName) {
            "com.android.systemui" -> {
                XposedBridge.log("[YuClip] loaded into ${lpparam.packageName}")
                runCatching { hookApplication(lpparam.classLoader) }
                    .onFailure { XposedBridge.log("[YuClip] SystemUI hook failed: $it") }
            }
            "android", "system" -> {
                if (lpparam.processName == "system_server") {
                    XposedBridge.log("[YuClip] loaded into system_server")
                    runCatching { NotificationCapture.install(lpparam.classLoader) }
                        .onFailure { XposedBridge.log("[YuClip] notification hook failed: $it") }
                }
            }
            "com.android.providers.telephony" -> {
                XposedBridge.log("[YuClip] loaded into telephony provider")
                runCatching { SmsCapture.install(lpparam.classLoader) }
                    .onFailure { XposedBridge.log("[YuClip] SMS hook failed: $it") }
            }
        }
    }

    private fun marker(msg: String) {
        runCatching { File("/data/local/tmp/yuclipboard-module.log").appendText("$msg\n") }
    }

    private fun hookApplication(classLoader: ClassLoader) {
        XposedBridge.hookAllMethods(android.app.Application::class.java, "onCreate", object : XC_MethodHook() {
            override fun afterHookedMethod(param: MethodHookParam) {
                val app = param.thisObject as? Context ?: return
                runCatching { attach(app, classLoader) }
                    .onFailure { XposedBridge.log("[YuClip] SystemUI attach failed: $it") }
            }
        })
    }

    private fun attach(ctx: Context, classLoader: ClassLoader) {
        runCatching { DeviceOpsModule.register(ctx) }
            .onFailure { SystemUiEngine.log("device ops registration failed: ${it.message}") }
        SystemUiEngine.start(ctx)
        NotificationCapture.installSystemUi(classLoader)
    }
}
