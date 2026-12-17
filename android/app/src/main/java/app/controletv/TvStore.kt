package app.controletv

import android.content.Context

/**
 * TV pareada guardada só neste aparelho, em armazenamento privado
 * do app e fora de backup. A chave de pareamento e o sha256 do
 * certificado da TV ficam aqui e em nenhum outro lugar.
 */
data class SavedTv(
    val name: String,
    /** Sistema da TV, no nome que o núcleo entende. Formato antigo
     * sem o campo era sempre LG webOS e migra para ele. */
    val system: String = "lg-webos",
    val ip: String,
    val clientKey: String?,
    val certSha256: String?,
    val macWifi: String?,
    val macWired: String?,
    val uuid: String?,
    /** Nome devolvido pela própria TV ao conectar, de qualquer
     * marca. Atualiza a cada conexão. */
    val tvName: String? = null,
    /** Nome escolhido por quem usa, guardado só neste aparelho.
     * Tem prioridade sobre o nome da TV; apagar volta ao da TV. */
    val customName: String? = null,
) {
    /** Nome exibido: o escolhido, senão o da TV, senão o salvo. */
    val displayName: String
        get() = customName?.takeIf { it.isNotBlank() }
            ?: tvName?.takeIf { it.isNotBlank() }
            ?: name

    /** MACs para Wake-on-LAN: wifi e cabo, os dois. Mandar só para
     * um nunca acorda a TV que está na outra interface. */
    val macs: List<String> get() = listOfNotNull(macWifi, macWired)
}

object TvStore {

    private const val PREFS = "controle_tv"

    private fun prefs(ctx: Context) =
        ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun saved(ctx: Context): SavedTv? {
        val p = prefs(ctx)
        val ip = p.getString("ip", null) ?: return null
        return SavedTv(
            name = p.getString("name", null) ?: "LG TV",
            system = p.getString("system", null) ?: "lg-webos",
            ip = ip,
            clientKey = p.getString("client_key", null),
            certSha256 = p.getString("cert_sha256", null),
            macWifi = p.getString("mac_wifi", null),
            macWired = p.getString("mac_wired", null),
            uuid = p.getString("uuid", null),
            tvName = p.getString("tv_name", null),
            customName = p.getString("custom_name", null),
        )
    }

    fun save(ctx: Context, tv: SavedTv) {
        prefs(ctx).edit()
            .putString("name", tv.name)
            .putString("system", tv.system)
            .putString("ip", tv.ip)
            .putString("client_key", tv.clientKey)
            .putString("cert_sha256", tv.certSha256)
            .putString("mac_wifi", tv.macWifi)
            .putString("mac_wired", tv.macWired)
            .putString("uuid", tv.uuid)
            .putString("tv_name", tv.tvName)
            .putString("custom_name", tv.customName)
            .apply()
    }

    fun clear(ctx: Context) {
        prefs(ctx).edit().clear().apply()
    }
}

/** Nome do sistema para mostrar na tela. */
fun systemLabel(system: String?): String = when (system) {
    "lg-webos", null, "" -> "LG webOS"
    else -> system
}
