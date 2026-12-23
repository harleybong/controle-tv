package app.controletv

import android.content.Context
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/**
 * Atualização automática pelo GitHub desde a primeira versão, no
 * mesmo padrão do Recomp Save Sync: consulta a última release do
 * próprio repositório pela API pública, compara com a versão
 * instalada e, havendo nova, baixa o APK e abre o instalador do
 * sistema. Sem root não há instalação silenciosa.
 *
 * A rede aqui é a única saída do app além da rede local da TV, e só
 * acontece na verificação de atualização.
 */
object UpdateChecker {

    // Repositório do projeto. Confirmar o nome ao criar o repositório.
    private const val REPO = "harleybong/controle-tv"
    private const val LATEST_URL =
        "https://api.github.com/repos/$REPO/releases/latest"
    private const val PREF_LAST_CHECK = "last_update_check"

    data class Release(
        val tag: String,
        val version: String,
        val apkUrl: String?,
        val notes: String?,
    )

    fun latest(): Release? {
        return try {
            val c = URL(LATEST_URL).openConnection() as HttpURLConnection
            c.requestMethod = "GET"
            c.connectTimeout = 15_000
            c.readTimeout = 15_000
            c.setRequestProperty("Accept", "application/vnd.github+json")
            c.setRequestProperty(
                "User-Agent", "Remo/${BuildConfig.VERSION_NAME} (Android)"
            )
            if (c.responseCode != 200) {
                c.disconnect()
                return null
            }
            val body = c.inputStream.bufferedReader().use { it.readText() }
            c.disconnect()
            val root = JSONObject(body)
            val tag = root.optString("tag_name").takeIf { it.isNotBlank() }
                ?: return null
            var apkUrl: String? = null
            val assets = root.optJSONArray("assets")
            if (assets != null) {
                for (i in 0 until assets.length()) {
                    val a = assets.getJSONObject(i)
                    if (a.optString("name").endsWith(".apk", ignoreCase = true)) {
                        apkUrl = a.optString("browser_download_url")
                            .takeIf { it.isNotBlank() }
                        break
                    }
                }
            }
            Release(
                tag = tag,
                version = tag.trimStart('v', 'V'),
                apkUrl = apkUrl,
                notes = root.optString("body").takeIf { it.isNotBlank() },
            )
        } catch (_: Exception) {
            null
        }
    }

    fun isNewer(current: String, latest: String): Boolean {
        val cur = current.trim().trimStart('v', 'V')
        val lat = latest.trim().trimStart('v', 'V')
        if (cur == lat) return false
        val curParts = cur.split("-", limit = 2)
        val latParts = lat.split("-", limit = 2)
        val cmp = compareNumeric(curParts[0], latParts[0])
        if (cmp != 0) return cmp < 0
        return curParts.size > 1 && latParts.size == 1
    }

    private fun compareNumeric(a: String, b: String): Int {
        val ap = a.split(".").map { it.toIntOrNull() ?: 0 }
        val bp = b.split(".").map { it.toIntOrNull() ?: 0 }
        val n = maxOf(ap.size, bp.size)
        for (i in 0 until n) {
            val d = (ap.getOrElse(i) { 0 }) - (bp.getOrElse(i) { 0 })
            if (d != 0) return d
        }
        return 0
    }

    enum class DownloadError { NO_FILE, HTTP, INCOMPLETE, NETWORK }

    sealed class DownloadResult {
        data class Success(val file: File) : DownloadResult()
        data class Failure(
            val reason: DownloadError,
            val detail: Int = 0,
        ) : DownloadResult()
    }

    /** Baixa o APK reportando progresso de 0 a 100, ou -1 quando o
     * servidor não informa o tamanho. Erro volta com motivo para a
     * tela mostrar e oferecer tentar de novo. Tamanho conferido
     * contra o anunciado, arquivo parcial nunca vira instalador. */
    fun downloadApk(
        ctx: Context,
        release: Release,
        onProgress: (Int) -> Unit = {},
    ): DownloadResult {
        val url = release.apkUrl
            ?: return DownloadResult.Failure(DownloadError.NO_FILE)
        return try {
            val c = URL(url).openConnection() as HttpURLConnection
            c.requestMethod = "GET"
            c.connectTimeout = 15_000
            c.readTimeout = 120_000
            c.setRequestProperty(
                "User-Agent", "Remo/${BuildConfig.VERSION_NAME} (Android)"
            )
            if (c.responseCode != 200) {
                val code = c.responseCode
                c.disconnect()
                return DownloadResult.Failure(DownloadError.HTTP, code)
            }
            val total = c.contentLengthLong
            val dir = File(ctx.cacheDir, "update").apply { mkdirs() }
            val out = File(dir, "remo-${release.tag}.apk")
            var done = 0L
            var lastPercent = -2
            c.inputStream.use { input ->
                out.outputStream().use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        output.write(buffer, 0, read)
                        done += read
                        val percent = if (total > 0) {
                            ((done * 100) / total).toInt().coerceIn(0, 100)
                        } else {
                            -1
                        }
                        if (percent != lastPercent) {
                            lastPercent = percent
                            onProgress(percent)
                        }
                    }
                }
            }
            c.disconnect()
            if (done <= 0 || (total > 0 && done != total)) {
                out.delete()
                DownloadResult.Failure(DownloadError.INCOMPLETE)
            } else {
                onProgress(100)
                DownloadResult.Success(out)
            }
        } catch (_: Exception) {
            DownloadResult.Failure(DownloadError.NETWORK)
        }
    }

    fun checkedToday(ctx: Context): Boolean {
        val last = ctx.getSharedPreferences("controle_tv", Context.MODE_PRIVATE)
            .getLong(PREF_LAST_CHECK, 0L)
        return last > 0L && System.currentTimeMillis() - last < 24L * 60 * 60 * 1000
    }

    fun markChecked(ctx: Context) {
        ctx.getSharedPreferences("controle_tv", Context.MODE_PRIVATE).edit()
            .putLong(PREF_LAST_CHECK, System.currentTimeMillis()).apply()
    }
}
