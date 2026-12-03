package app.syncboard.daemon

import android.os.Build
import android.util.Base64
import app.syncboard.proto.Crypto
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

class Pc(
    val id: String,
    var name: String,
    val psk: ByteArray,
    /** Known addresses, most recent first. */
    val hosts: MutableList<String>,
    var port: Int,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("id", id).put("name", name).put("port", port)
        .put("psk", Base64.encodeToString(psk, Base64.NO_WRAP))
        .put("hosts", JSONArray(hosts))

    fun rememberHost(h: String) {
        hosts.remove(h)
        hosts.add(0, h)
        while (hosts.size > 6) hosts.removeAt(hosts.size - 1)
    }

    companion object {
        fun fromJson(o: JSONObject) = Pc(
            id = o.getString("id"),
            name = o.optString("name", "PC"),
            psk = Base64.decode(o.getString("psk"), Base64.NO_WRAP),
            hosts = o.optJSONArray("hosts")?.let { a -> MutableList(a.length()) { a.getString(it) } } ?: mutableListOf(),
            port = o.optInt("port", Config.PORT),
        )
    }
}

class Settings(
    var syncText: Boolean = true,
    var syncImages: Boolean = true,
    var autoAcceptFiles: Boolean = true,
    var paused: Boolean = false,
    /** Turn off Android 12+'s "pasted from clipboard" toast (a system-wide setting). */
    var hideAccessToast: Boolean = true,
    /** Put new screenshots on the phone and PC clipboards. */
    var copyScreenshots: Boolean = true,
    /** Put new camera photos (DCIM/Camera) on the phone and PC clipboards. */
    var copyCameraPhotos: Boolean = false,
    /** Also new images in these folders (MediaStore relative paths, e.g. "Pictures/WeiXin"). */
    var copyFolders: List<String> = emptyList(),
    /** Send the verification code of each new text message to the PCs (not the message). */
    var syncSmsCodes: Boolean = true,
    /** Send every new text message (sender and text) to the PCs, to show as a notification. */
    var syncSms: Boolean = true,
    /**
     * Pass app notifications to the PCs (and find codes in 5G messages, which never reach
     * the SMS database). Needs the app's notification listener, granted by the daemon.
     */
    var syncNotifications: Boolean = true,
    /**
     * Switch developer options off once a PC has set this phone up over adb (the system
     * advises against leaving them on). The app switches them on briefly whenever the
     * service has to be restarted.
     */
    var autoDisableDevOptions: Boolean = true,
    /** Days to keep images received from a PC on disk; 0 = keep forever. */
    var imageRetainDays: Int = 3,
    /** Upper bound for those images, in MB (oldest go first). 0 = no limit. */
    var imageCacheMb: Int = 300,
    // Cloud relay (see docs/cloud-relay-and-mail.md). The device key is an Ed25519 PKCS#8
    // private key and its X.509 public key, both base64: the server only knows the public half.
    var cloudEnabled: Boolean = false,
    var cloudDevice: String? = null,
    var cloudPriv: String? = null,
    var cloudPub: String? = null,
    /** Pass phone notifications to the PC through the server (category decides clipboard). */
    var cloudNotif: Boolean = true,
    /** Days the server keeps notification summaries; 0 = forever. */
    var cloudRetention: Int = 30,
    /** Server-side QQ mail sync, toggled from the phone. */
    var cloudMail: Boolean = false,
    var mailQuiet: Boolean = false,
    var mailQuietStart: Int = 22,
    var mailQuietEnd: Int = 8,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("syncText", syncText).put("syncImages", syncImages)
        .put("autoAcceptFiles", autoAcceptFiles).put("paused", paused)
        .put("hideAccessToast", hideAccessToast).put("copyScreenshots", copyScreenshots)
        .put("autoDisableDevOptions", autoDisableDevOptions)
        .put("syncSmsCodes", syncSmsCodes).put("syncSms", syncSms).put("syncNotifications", syncNotifications).put("copyCameraPhotos", copyCameraPhotos).put("copyFolders", JSONArray(copyFolders))
        .put("imageRetainDays", imageRetainDays).put("imageCacheMb", imageCacheMb)
        .put("cloudEnabled", cloudEnabled).put("cloudDevice", cloudDevice ?: JSONObject.NULL)
        .put("cloudPriv", cloudPriv ?: JSONObject.NULL).put("cloudPub", cloudPub ?: JSONObject.NULL)
        .put("cloudNotif", cloudNotif).put("cloudRetention", cloudRetention).put("cloudMail", cloudMail)
        .put("mailQuiet", mailQuiet).put("mailQuietStart", mailQuietStart).put("mailQuietEnd", mailQuietEnd)

    fun update(o: JSONObject) {
        if (o.has("syncText")) syncText = o.getBoolean("syncText")
        if (o.has("syncImages")) syncImages = o.getBoolean("syncImages")
        if (o.has("autoAcceptFiles")) autoAcceptFiles = o.getBoolean("autoAcceptFiles")
        if (o.has("paused")) paused = o.getBoolean("paused")
        if (o.has("hideAccessToast")) hideAccessToast = o.getBoolean("hideAccessToast")
        if (o.has("copyScreenshots")) copyScreenshots = o.getBoolean("copyScreenshots")
        if (o.has("autoDisableDevOptions")) autoDisableDevOptions = o.getBoolean("autoDisableDevOptions")
        if (o.has("syncSmsCodes")) syncSmsCodes = o.getBoolean("syncSmsCodes")
        if (o.has("syncSms")) syncSms = o.getBoolean("syncSms")
        if (o.has("syncNotifications")) syncNotifications = o.getBoolean("syncNotifications")
        if (o.has("copyCameraPhotos")) copyCameraPhotos = o.getBoolean("copyCameraPhotos")
        o.optJSONArray("copyFolders")?.let { a -> copyFolders = List(a.length()) { a.getString(it) }.distinct() }
        if (o.has("imageRetainDays")) imageRetainDays = o.getInt("imageRetainDays").coerceIn(0, 365)
        if (o.has("imageCacheMb")) imageCacheMb = o.getInt("imageCacheMb").coerceIn(0, 10_000)
        if (o.has("cloudEnabled")) cloudEnabled = o.getBoolean("cloudEnabled")
        if (o.has("cloudDevice")) cloudDevice = o.optString("cloudDevice").ifEmpty { null }
        if (o.has("cloudPriv")) cloudPriv = o.optString("cloudPriv").ifEmpty { null }
        if (o.has("cloudPub")) cloudPub = o.optString("cloudPub").ifEmpty { null }
        if (o.has("cloudNotif")) cloudNotif = o.getBoolean("cloudNotif")
        if (o.has("cloudRetention")) cloudRetention = o.getInt("cloudRetention").coerceIn(0, 90)
        if (o.has("cloudMail")) cloudMail = o.getBoolean("cloudMail")
        if (o.has("mailQuiet")) mailQuiet = o.getBoolean("mailQuiet")
        if (o.has("mailQuietStart")) mailQuietStart = o.getInt("mailQuietStart").coerceIn(0, 23)
        if (o.has("mailQuietEnd")) mailQuietEnd = o.getInt("mailQuietEnd").coerceIn(0, 23)
    }
}

/** Daemon state, persisted as JSON. */
class Config private constructor(private val file: File) {
    var deviceId: String = Crypto.randomId()
    var name: String = Build.MODEL ?: "Android"
    val pcs = mutableListOf<Pc>()
    val settings = Settings()
    /** Apps the user let use this daemon (TwinFile): package name -> uid at approval time. */
    val clients = mutableMapOf<String, Int>()

    @Synchronized
    fun save() {
        val o = JSONObject()
            .put("deviceId", deviceId).put("name", name)
            .put("pcs", JSONArray(pcs.map { it.toJson() }))
            .put("settings", settings.toJson())
            .put("clients", JSONObject().also { o -> clients.forEach { (k, v) -> o.put(k, v) } })
        file.parentFile?.mkdirs()
        val tmp = File(file.path + ".tmp")
        tmp.writeText(o.toString(2))
        tmp.renameTo(file)
    }

    @Synchronized
    fun pc(id: String) = pcs.firstOrNull { it.id == id }

    @Synchronized
    fun upsert(pc: Pc) {
        pcs.removeAll { it.id == pc.id }
        pcs.add(pc)
        save()
    }

    @Synchronized
    fun remove(id: String) {
        pcs.removeAll { it.id == id }
        save()
    }

    companion object {
        const val PORT = 53317

        fun load(file: File): Config {
            val c = Config(file)
            runCatching {
                val o = JSONObject(file.readText())
                c.deviceId = o.getString("deviceId")
                c.name = o.optString("name", c.name)
                o.optJSONArray("pcs")?.let { a -> for (i in 0 until a.length()) c.pcs.add(Pc.fromJson(a.getJSONObject(i))) }
                o.optJSONObject("settings")?.let { c.settings.update(it) }
                o.optJSONObject("clients")?.let { cl -> cl.keys().forEach { k -> c.clients[k] = cl.getInt(k) } }
            }
            c.save()
            return c
        }
    }
}
