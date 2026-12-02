package app.syncboard.ui

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Bundle
import android.widget.Toast

/**
 * 云端通知上的「复制验证码」入口。
 *
 * HyperOS 17 会把**后台进程**（包括 system uid 的 SystemUI 模块）调 `setPrimaryClip` 的写入静默丢掉，
 * 但前台 Activity 写入是允许的，所以这里用一个透明 Activity：点通知 → 在前台写剪贴板 → Toast → 退出。
 */
class CopyCodeActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val code = intent.getStringExtra("code").orEmpty()
            .ifEmpty { intent.data?.getQueryParameter("code").orEmpty() }
        if (code.isNotEmpty()) {
            runCatching {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val label = intent.getStringExtra("label") ?: "SyncBoard"
                cm.setPrimaryClip(ClipData.newPlainText(label, code))
                val back = cm.primaryClip?.takeIf { it.itemCount > 0 }
                    ?.getItemAt(0)?.coerceToText(this)?.toString().orEmpty()
                android.util.Log.i("SyncBoard", "copy code $code -> readback ${if (back == code) "ok" else back.ifEmpty { "empty" }}")
                Toast.makeText(this, "已复制验证码 $code", Toast.LENGTH_SHORT).show()
            }
        }
        finish()
    }
}
