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
    /** Nome real devolvido pela própria TV, de qualquer marca,
     * pela descoberta ou ao conectar. Nunca guarda modelo. */
    val tvName: String? = null,
    /** Modelo da TV, separado do nome real. Só reserva de
     * exibição quando não há nome nenhum. */
    val tvModel: String? = null,
    /** Nome escolhido por quem usa, guardado só neste aparelho.
     * Tem prioridade sobre o nome da TV; apagar volta ao da TV. */
    val customName: String? = null,
) {
    /** Nome exibido, mesma regra do núcleo para todas as marcas:
     * o escolhido, depois o nome real da TV, depois o modelo,
     * depois o genérico salvo. Modelo nunca passa na frente de
     * nome real. */
    val displayName: String
        get() = customName?.takeIf { it.isNotBlank() }
            ?: tvName?.takeIf { it.isNotBlank() }
            ?: tvModel?.takeIf { it.isNotBlank() }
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
            tvModel = p.getString("tv_model", null),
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
            .putString("tv_model", tv.tvModel)
            .putString("custom_name", tv.customName)
            .apply()
    }

    /** Idioma escolhido na mão, "pt", "en" ou "es". Nulo segue o
     * idioma do sistema, que é o padrão. */
    fun languageChoice(ctx: Context): String? =
        prefs(ctx).getString("language", null)
            ?.takeIf { it == "pt" || it == "en" || it == "es" }

    fun saveLanguage(ctx: Context, choice: String?) {
        prefs(ctx).edit().putString("language", choice).apply()
    }

    fun clear(ctx: Context) {
        prefs(ctx).edit().clear().apply()
    }
}

/** Nome do sistema para mostrar na tela. */
fun systemLabel(system: String?): String = when (system) {
    "lg-webos", null, "" -> "LG webOS"
    "samsung-tizen" -> "Samsung Tizen"
    else -> system
}
