package app.controletv

import android.content.Context
import android.net.ConnectivityManager
import android.net.wifi.WifiManager
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.util.concurrent.Executors
import java.util.concurrent.Future

/**
 * Fachada da interface para o núcleo Rust.
 *
 * Comandos rodam numa thread só, na ordem dos toques, e eventos da
 * TV chegam por outra thread que recolhe a fila do núcleo. Nada aqui
 * faz polling rápido em segundo plano: sem tela aberta, sem trabalho.
 */
class TvController(
    private val ctx: Context,
    private val onEvent: (JSONObject) -> Unit,
) {

    private val sessionId: Long =
        if (RustCore.available) RustCore.nativeCreate() else 0L
    private val executor = Executors.newSingleThreadExecutor()
    @Volatile
    private var polling = false
    private var eventThread: Thread? = null

    val coreAvailable: Boolean get() = RustCore.available && sessionId != 0L

    /** Executa um comando JSON no núcleo e devolve o campo result. */
    fun command(cmd: JSONObject): Future<JSONObject> =
        executor.submit<JSONObject> { commandBlocking(cmd) }

    /** Idioma efetivo da tela, para os erros do núcleo Rust
     * saírem no mesmo idioma. Sistema fora dos três cai em inglês,
     * igual aos recursos de texto. */
    private fun languageCode(): String {
        val language = ctx.resources.configuration.locales.get(0)?.language
        return if (language == "pt" || language == "es") language else "en"
    }

    private fun withLanguage(cmd: JSONObject): JSONObject =
        cmd.put("lang", languageCode())

    fun commandBlocking(cmd: JSONObject): JSONObject {
        check(coreAvailable) { ctx.getString(R.string.core_unavailable) }
        val raw = RustCore.nativeCommand(sessionId, withLanguage(cmd).toString())
            ?: throw IllegalStateException(ctx.getString(R.string.core_no_response))
        val out = JSONObject(raw)
        if (!out.optBoolean("ok")) {
            throw IllegalStateException(
                out.optString("error")
                    .ifBlank { ctx.getString(R.string.core_error_no_detail) }
            )
        }
        return out.optJSONObject("result") ?: JSONObject()
    }

    private fun commandArrayBlocking(cmd: JSONObject): JSONArray {
        check(coreAvailable) { ctx.getString(R.string.core_unavailable) }
        val raw = RustCore.nativeCommand(sessionId, withLanguage(cmd).toString())
            ?: throw IllegalStateException(ctx.getString(R.string.core_no_response))
        val out = JSONObject(raw)
        if (!out.optBoolean("ok")) {
            throw IllegalStateException(
                out.optString("error")
                    .ifBlank { ctx.getString(R.string.core_error_no_detail) }
            )
        }
        return out.optJSONArray("result") ?: JSONArray()
    }

    /** MulticastLock durante descoberta SSDP, senão o Android
     * descarta as respostas. Vale para descobrir e para conectar,
     * porque ao conectar o núcleo também pergunta o nome real da
     * TV por SSDP quando o protocolo não devolve. */
    private fun <T> withMulticastLock(block: () -> T): T {
        val wifi = ctx.applicationContext
            .getSystemService(Context.WIFI_SERVICE) as WifiManager
        val lock = wifi.createMulticastLock("remo-ssdp").apply {
            setReferenceCounted(false)
            acquire()
        }
        try {
            return block()
        } finally {
            try {
                lock.release()
            } catch (_: Exception) {
            }
        }
    }

    fun discover(): Future<JSONArray> = executor.submit<JSONArray> {
        withMulticastLock {
            val cmd = JSONObject().put("op", "discover")
            localIp()?.let { cmd.put("localIp", it) }
            commandArrayBlocking(cmd)
        }
    }

    fun connect(
        ip: String,
        clientKey: String?,
        certSha256: String?,
        system: String = "lg-webos",
        known: SavedTv? = null,
    ): Future<JSONObject> = executor.submit<JSONObject> {
        withMulticastLock {
            commandBlocking(
                JSONObject()
                    .put("op", "connect")
                    .put("ip", ip)
                    .put("system", system)
                    .apply {
                        clientKey?.let { put("clientKey", it) }
                        certSha256?.let { put("certSha256", it) }
                        // Dados guardados: o núcleo pula as
                        // leituras deles e reconecta mais rápido.
                        known?.tvName?.let { put("knownTvName", it) }
                        known?.tvModel?.let { put("knownTvModel", it) }
                        known?.macWifi?.let { put("knownMacWifi", it) }
                        known?.macWired?.let { put("knownMacWired", it) }
                    }
            )
        }
    }

    fun disconnect() {
        executor.execute {
            runCatching { commandBlocking(JSONObject().put("op", "disconnect")) }
        }
    }

    fun button(name: String): Future<JSONObject> =
        command(JSONObject().put("op", "button").put("name", name))

    fun wake(macs: List<String>, ip: String): Future<JSONObject> = command(
        JSONObject()
            .put("op", "wake")
            .put("macs", JSONArray(macs))
            .put("ip", ip)
            .apply { broadcastIp()?.let { put("broadcast", it) } }
    )

    fun simple(op: String): Future<JSONObject> =
        command(JSONObject().put("op", op))

    fun withField(op: String, field: String, value: Any): Future<JSONObject> =
        command(JSONObject().put("op", op).put(field, value))

    /** Relatório de conexão copiável, sem dado pessoal. O núcleo
     * monta o texto do sistema da TV salva, mesmo sem conexão
     * aberta, para quem testar numa TV real mandar evidência. */
    fun connectionReport(tv: SavedTv): Future<JSONObject> = command(
        JSONObject()
            .put("op", "connection_report")
            .put("system", tv.system)
            .put("ip", tv.ip)
            .apply {
                tv.clientKey?.let { put("clientKey", it) }
                tv.certSha256?.let { put("certSha256", it) }
                tv.tvModel?.let { put("knownTvModel", it) }
            }
    )

    fun listApps(): Future<JSONArray> = executor.submit<JSONArray> {
        commandArrayBlocking(JSONObject().put("op", "list_apps"))
    }

    fun listInputs(): Future<JSONArray> = executor.submit<JSONArray> {
        commandArrayBlocking(JSONObject().put("op", "list_inputs"))
    }

    /**
     * Começa a recolher eventos: pareamento, volume, teclado, queda.
     * Só com o app em primeiro plano; em segundo plano ninguém
     * recolhe e a fila do núcleo guarda os eventos para a volta.
     * A espera longa é barata porque o núcleo dorme até um evento
     * chegar, sem laço de espera ativa.
     */
    @Synchronized
    fun startEvents() {
        if (!coreAvailable) return
        val atual = eventThread
        if (atual != null && atual.isAlive) {
            // Thread anterior ainda saindo da espera: reaproveita,
            // para nunca existirem duas recolhendo ao mesmo tempo.
            polling = true
            return
        }
        polling = true
        eventThread = Thread {
            while (polling) {
                try {
                    val raw = RustCore.nativeCommand(
                        sessionId,
                        withLanguage(
                            JSONObject().put("op", "poll_events")
                                .put("waitMs", 5000)
                        ).toString()
                    ) ?: continue
                    val out = JSONObject(raw)
                    val events = out.optJSONArray("result") ?: continue
                    for (i in 0 until events.length()) {
                        events.optJSONObject(i)?.let(onEvent)
                    }
                } catch (_: Exception) {
                    Thread.sleep(500)
                }
            }
        }.apply {
            isDaemon = true
            name = "remo-events"
            start()
        }
    }

    @Synchronized
    fun stopEvents() {
        polling = false
    }

    fun close() {
        stopEvents()
        disconnect()
        executor.shutdown()
        if (sessionId != 0L) {
            Thread { RustCore.nativeDestroy(sessionId) }.start()
        }
    }

    private fun localIp(): String? {
        val cm = ctx.getSystemService(Context.CONNECTIVITY_SERVICE)
            as ConnectivityManager
        val network = cm.activeNetwork ?: return null
        val props = cm.getLinkProperties(network) ?: return null
        return props.linkAddresses
            .map { it.address }
            .filterIsInstance<Inet4Address>()
            .firstOrNull { !it.isLoopbackAddress }
            ?.hostAddress
    }

    @Suppress("DEPRECATION")
    private fun broadcastIp(): String? {
        val wifi = ctx.applicationContext
            .getSystemService(Context.WIFI_SERVICE) as WifiManager
        val dhcp = wifi.dhcpInfo ?: return null
        val broadcast = (dhcp.ipAddress and dhcp.netmask) or dhcp.netmask.inv()
        if (broadcast == 0) return null
        return listOf(0, 8, 16, 24)
            .joinToString(".") { ((broadcast shr it) and 0xFF).toString() }
    }
}
