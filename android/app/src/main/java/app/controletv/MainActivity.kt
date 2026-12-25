package app.controletv

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.LruCache
import android.text.InputType
import android.text.SpannableString
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.GridLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.Calendar
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.Future

/**
 * Telas do Remo, na interface aprovada inspirada no
 * Nightjar: fundo escuro azulado com brilho nos cantos, cartões de
 * vidro, destaque em degradê verde-água para azul e navegação em
 * barra flutuante igual à do Recomp, pílula solta das bordas com
 * ícone e nome. Quatro telas: Início, Controle, Apps e Teclado.
 * Com TV salva o app abre direto no Controle dela, pulando o
 * Início, que continua a um toque na barra.
 */
class MainActivity : Activity() {

    /** Idioma escolhido no Início, ou o do sistema quando nada foi
     * escolhido. Vale para a tela inteira, diálogos e toasts. */
    override fun attachBaseContext(newBase: Context) {
        val choice = TvStore.languageChoice(newBase)
        if (choice == null) {
            super.attachBaseContext(newBase)
            return
        }
        val locale = Locale(choice)
        Locale.setDefault(locale)
        val config = Configuration(newBase.resources.configuration)
        config.setLocale(locale)
        super.attachBaseContext(newBase.createConfigurationContext(config))
    }

    private enum class Tab { HOME, CONTROL, APPS, KEYBOARD }

    private val handler = Handler(Looper.getMainLooper())
    private val iconExecutor = Executors.newFixedThreadPool(4)
    // Ícones já reduzidos ao tamanho de exibição, teto de 4 MB:
    // remontar a aba não baixa nem decodifica de novo.
    private val iconCache = object : LruCache<String, Bitmap>(4 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.byteCount
    }

    private lateinit var controller: TvController
    private var tab = Tab.HOME
    private var saved: SavedTv? = null
    private var connected = false
    private var connecting = false
    private var turnedOffByUser = false
    private var foreground = false
    private var status = ""
    private var muted = false
    private var discovered = JSONArray()
    private var searching = false
    private var apps: JSONArray? = null
    private var inputs: JSONArray? = null
    private var keyboardText = ""
    // Campo de texto focado na TV: só marca a aba Teclado com um
    // ponto, nunca troca de aba sozinho.
    private var fieldFocused = false
    private var ipText = ""
    /** Sistema escolhido ao adicionar pelo IP, quando a descoberta
     * não achou a TV para dizer a marca dela. */
    private var ipSystem = "lg-webos"
    private var targetName = "LG TV"
    /** Nome real vindo da descoberta, para gravar ao parear. */
    private var targetTvName: String? = null
    private var targetSystem = "lg-webos"
    private var targetUuid: String? = null

    private var statusLabel: TextView? = null
    // Última aba e último conjunto de abas desenhados: animação de
    // entrada só em troca de aba ou de contexto da barra. Render
    // repetido na mesma tela, como os da busca de TV, não zera
    // alpha nem reanima, senão a tela pisca a cada redesenho.
    private var lastRenderedTab: Tab? = null
    private var lastVisibleTabs: List<Tab>? = null
    private var contentScroll: ScrollView? = null
    private var searchButton: Button? = null
    private var emptyHint: TextView? = null
    private var keyboardDot: View? = null
    private var keyboardBarButton: Button? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        status = getString(R.string.status_searching_tv)
        controller = TvController(this) { event ->
            runOnUiThread { onTvEvent(event) }
        }
        saved = TvStore.saved(this)
        if (!controller.coreAvailable) {
            status = getString(R.string.core_unavailable)
            tab = Tab.HOME
            render()
            return
        }
        val tv = saved
        if (tv != null) {
            // Decisão aprovada: abre direto na TV salva.
            tab = Tab.CONTROL
            targetName = tv.displayName
            targetTvName = tv.tvName
            targetSystem = tv.system
            targetUuid = tv.uuid
            status = getString(R.string.status_connecting_to, tv.displayName)
            connecting = true
            render()
            connectTo(tv.ip, tv.clientKey, tv.certSha256, tv.system)
        } else {
            tab = Tab.HOME
            status = getString(R.string.status_no_saved_tv)
            render()
            searchTvs()
        }
        checkUpdateAutomatic()
    }

    override fun onResume() {
        super.onResume()
        foreground = true
        if (!::controller.isInitialized) return
        // Eventos só em primeiro plano. Na volta, a fila do núcleo
        // entrega o que chegou, inclusive campo de texto focado na
        // TV, que só acende o ponto da aba Teclado, sem trocar de
        // aba na volta.
        controller.startEvents()
        // A conexão costuma cair com o app em segundo plano, wifi
        // economizando energia ou a TV fechando o soquete parado, e
        // nada reconectava na volta. Agora reconecta sozinho com a
        // chave guardada, sem novo aviso de pareamento.
        if (saved != null && controller.coreAvailable &&
            !connecting && !turnedOffByUser
        ) {
            if (!connected) {
                reconnectSaved()
            } else {
                verifyConnection()
            }
        }
    }

    override fun onPause() {
        foreground = false
        if (::controller.isInitialized) controller.stopEvents()
        super.onPause()
    }

    /** Confere se a conexão que a tela acha viva ainda vive no
     * núcleo e na TV, com ping de 1 segundo no núcleo. Morta de
     * qualquer lado, reconecta na hora, sem a espera de 10
     * segundos que fazia o reabrir demorar. */
    private fun verifyConnection() {
        await(controller.simple("status"), { result ->
            if (!result.optBoolean("connected", false)) {
                connected = false
                reconnectSaved()
            } else {
                await(controller.simple("ping"), { volumeResult ->
                    // Mudo vazio é sistema que não lê esse estado,
                    // como a Samsung neste canal. Não inventa valor.
                    if (volumeResult.has("muted") &&
                        !volumeResult.isNull("muted")
                    ) {
                        setMuted(volumeResult.optBoolean("muted", muted))
                    }
                    // TV em espera com a tela achando que está
                    // conectada: marca desconectada sem reconectar
                    // em laço contra uma TV desligada.
                    if (volumeResult.optString("powerState")
                            .equals("standby", ignoreCase = true)
                    ) {
                        connected = false
                        setStatus(getString(R.string.status_disconnected))
                        render()
                    }
                }, {
                    connected = false
                    reconnectSaved()
                })
            }
        }, {
            connected = false
            reconnectSaved()
        })
    }

    /** Reconecta na TV salva sem trocar de aba, com nova tentativa
     * curta se a TV recusar a primeira, comum logo depois de o
     * soquete antigo cair. */
    private fun reconnectSaved(tentativa: Int = 0) {
        val tv = saved ?: return
        if (connecting || turnedOffByUser) return
        targetName = tv.displayName
        targetTvName = tv.tvName
        targetSystem = tv.system
        targetUuid = tv.uuid
        setStatus(getString(R.string.status_reconnecting_to, tv.displayName))
        // Limpa soquete e estado velhos no núcleo antes, senão o
        // conectar devolve a conexão morta guardada. A fila de
        // comandos é uma só, então a ordem se mantém.
        controller.disconnect()
        connectTo(
            tv.ip, tv.clientKey, tv.certSha256, tv.system,
            keepTab = true, retry = tentativa,
        )
    }

    override fun onDestroy() {
        if (::controller.isInitialized) controller.close()
        iconExecutor.shutdown()
        super.onDestroy()
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        when {
            tab != Tab.HOME -> {
                tab = Tab.HOME
                render()
            }
            saved != null -> {
                tab = Tab.CONTROL
                render()
            }
            else -> super.onBackPressed()
        }
    }

    // ---------- eventos e comandos ----------

    private fun onTvEvent(event: JSONObject) {
        when (event.optString("type")) {
            "pairing_prompt" -> {
                setStatus(getString(R.string.pairing_prompt))
                toast(getString(R.string.pairing_prompt))
            }
            "connected" -> {
                connected = true
                setStatus(getString(R.string.status_connected))
            }
            "tv_name" -> {
                // Nome real atualizado em segundo plano depois da
                // reconexão rápida. Grava sem tocar no renomear.
                val nome = strOrNull(event, "tv_name")
                val atual = saved
                if (nome != null && atual != null && nome != atual.tvName) {
                    saved = atual.copy(tvName = nome)
                    TvStore.save(this, saved!!)
                    targetName = saved!!.displayName
                    render()
                }
            }
            "disconnected" -> {
                // Evento repetido de queda não redesenha a tela:
                // só a transição de conectado para desconectado,
                // ou aba que deixou de existir na barra.
                val estavaConectado = connected
                connected = false
                fieldFocused = false
                if (estavaConectado) {
                    setStatus(getString(R.string.status_connection_dropped))
                    render()
                } else if (tab !in visibleTabs()) {
                    render()
                }
            }
            else -> {
                val payload = event.optJSONObject("payload") ?: return
                if (payload.has("volume") || payload.has("volumeStatus")) {
                    // Só o mudo entra na tela. Com alto-falante
                    // externo por ARC, o número que o SSAP devolve
                    // é um contador da TV, não o nível real do
                    // aparelho de som, então número e barra de
                    // volume saíram da interface em vez de mentir.
                    val status = payload.optJSONObject("volumeStatus")
                    setMuted(when {
                        payload.has("muted") ->
                            payload.optBoolean("muted", muted)
                        status != null && status.has("muteStatus") ->
                            status.optBoolean("muteStatus", muted)
                        payload.has("muteStatus") ->
                            payload.optBoolean("muteStatus", muted)
                        else -> muted
                    })
                }
                val widget = payload.optJSONObject("currentWidget")
                if (widget != null) {
                    // Campo focado na TV não redireciona mais para
                    // Teclado: quem está em Controle fica em
                    // Controle e vai ao Teclado quando quiser. O
                    // aviso é um ponto discreto na aba, atualizado
                    // no lugar, sem redesenhar a tela nem piscar.
                    setFieldFocused(widget.optBoolean("focus"))
                }
            }
        }
    }

    private fun setFieldFocused(focused: Boolean) {
        if (fieldFocused == focused) return
        fieldFocused = focused
        updateKeyboardDot()
    }

    private fun updateKeyboardDot() {
        val show = fieldFocused && tab != Tab.KEYBOARD
        keyboardDot?.visibility = if (show) View.VISIBLE else View.GONE
        keyboardBarButton?.contentDescription =
            if (show) getString(R.string.tab_keyboard_field_open)
            else getString(R.string.tab_keyboard)
    }

    private fun <T> await(
        future: Future<T>,
        onOk: (T) -> Unit,
        onError: (String) -> Unit = { toast(it) },
    ) {
        Thread {
            try {
                val result = future.get()
                runOnUiThread { onOk(result) }
            } catch (e: Exception) {
                val message = e.cause?.message ?: e.message ?: getString(R.string.error_no_detail)
                runOnUiThread { onError(message) }
            }
        }.start()
    }

    private fun connectTo(
        ip: String,
        clientKey: String?,
        certSha256: String?,
        system: String,
        keepTab: Boolean = false,
        retry: Int = -1,
    ) {
        connecting = true
        if (retry < 0) setStatus(getString(R.string.status_connecting_to, targetName))
        val known = saved?.takeIf { it.ip == ip }
        await(controller.connect(ip, clientKey, certSha256, system, known), { info ->
            connecting = false
            connected = true
            turnedOffByUser = false
            val hello = info.optJSONObject("hello")
            val same = saved?.takeIf { it.ip == ip }
            val model = strOrNull(info, "tv_model") ?: same?.tvModel
            // Versões antigas gravavam o modelo como nome da TV.
            // Se o guardado é o modelo, ele não é nome real.
            val oldRealName = same?.tvName?.takeIf { it != model }
            val tv = SavedTv(
                name = targetTvName ?: same?.name ?: targetName,
                system = strOrNull(info, "system") ?: system,
                ip = ip,
                clientKey = strOrNull(info, "client_key") ?: clientKey,
                certSha256 = strOrNull(info, "cert_sha256") ?: certSha256,
                macWifi = strOrNull(info, "mac_wifi") ?: same?.macWifi,
                macWired = strOrNull(info, "mac_wired") ?: same?.macWired,
                uuid = targetUuid
                    ?: hello?.let { strOrNull(it, "deviceUUID") }
                    ?: same?.uuid,
                // Nome real novo atualiza o guardado, sem tocar no
                // nome escolhido no renomear local.
                tvName = strOrNull(info, "tv_name") ?: targetTvName ?: oldRealName,
                tvModel = model,
                customName = same?.customName,
            )
            saved = tv
            targetName = tv.displayName
            targetTvName = tv.tvName
            TvStore.save(this, tv)
            if (!keepTab) tab = Tab.CONTROL
            setStatus(getString(R.string.status_connected))
            strOrNull(info, "warning")?.let { toast(it) }
            // Apps e entradas carregam só ao abrir a aba Apps.
            // Zerar aqui evita mostrar lista de outra TV ou velha.
            apps = null
            inputs = null
            render()
            subscribeState()
            refreshVolume()
        }, { message ->
            connecting = false
            connected = false
            if (retry in 0..1 && foreground && !turnedOffByUser) {
                setStatus(getString(R.string.status_reconnecting_to, targetName))
                render()
                handler.postDelayed({
                    if (foreground && !connected) reconnectSaved(retry + 1)
                }, 500)
            } else {
                setStatus(message)
                render()
            }
        })
    }

    private fun subscribeState() {
        // Assinatura de volume é do SSAP da LG. Na Samsung este
        // canal não lê volume nem avisa campo de texto, então só o
        // registro de teclado genérico entra, que lá é sem efeito.
        if ((saved?.system ?: targetSystem) == "lg-webos") {
            await(controller.withField("subscribe", "uri", "ssap://audio/getVolume"), {})
        }
        await(controller.simple("ime_subscribe"), {})
    }

    /** Copia o relatório de conexão sem dado pessoal, para quem
     * testar numa TV real colar numa issue e a marca sair do
     * estado sem teste com evidência. */
    private fun copyConnectionReport(tv: SavedTv) {
        await(controller.connectionReport(tv), { result ->
            val report = strOrNull(result, "report")
            if (report.isNullOrBlank()) {
                toast(getString(R.string.error_no_detail))
            } else {
                val clipboard = getSystemService(Context.CLIPBOARD_SERVICE)
                    as ClipboardManager
                clipboard.setPrimaryClip(
                    android.content.ClipData.newPlainText("Remo", report)
                )
                toast(getString(R.string.report_copied))
            }
        }, { toast(it) })
    }

    /** Mudo vindo da TV, com a tela de Controle redesenhada só
     * quando o estado muda de verdade. */
    private fun setMuted(value: Boolean) {
        if (muted == value) return
        muted = value
        if (tab == Tab.CONTROL) render()
    }

    /** Atualiza só o estado de mudo vindo da TV. O nível numérico
     * não é exibido: em saída externa ele não é o nível real. */
    private fun refreshVolume() {
        await(controller.simple("get_volume"), { result ->
            if (result.has("muted") && !result.isNull("muted")) {
                setMuted(result.optBoolean("muted", muted))
            }
        }, {})
    }

    // Erro de requisição aparece na tela. Se foi queda de conexão,
    // o estado vira desconectado em vez de fingir que está tudo bem.
    private fun onRequestError(message: String) {
        toast(message)
        // Queda de conexão nos três idiomas do núcleo, para o
        // estado virar desconectado em qualquer idioma escolhido.
        val dropped = listOf(
            "caiu", "não respondeu", "sem conexão", "falha ao enviar",
            "dropped", "did not respond", "no connection", "failed to send",
            "se cayó", "no respondió", "sin conexión", "error al enviar",
        ).any { message.contains(it) }
        if (dropped) {
            connected = false
            setStatus(getString(R.string.status_disconnected))
            render()
        }
    }

    private fun refreshAppsAndInputs() {
        // Lista igual à já desenhada não redesenha: atualizar a
        // aba Apps não pode piscar a tela à toa.
        await(controller.listApps(), { result ->
            if (apps?.toString() != result.toString()) {
                apps = result
                if (tab == Tab.APPS) render()
            }
        }, { onRequestError(it) })
        await(controller.listInputs(), { result ->
            if (inputs?.toString() != result.toString()) {
                inputs = result
                if (tab == Tab.APPS) render()
            }
        }, { onRequestError(it) })
    }

    /** Botão de busca e aviso de lista vazia atualizados no lugar,
     * sem redesenhar a tela: começar e terminar uma busca não pode
     * piscar o Início inteiro. */
    private fun updateSearchButton() {
        searchButton?.apply {
            text = getString(
                if (searching) R.string.searching else R.string.search_tvs
            )
            isEnabled = !searching
        }
        emptyHint?.visibility =
            if (!searching && discovered.length() == 0) View.VISIBLE
            else View.GONE
    }

    /** Uma linha por TV: resposta repetida da mesma TV não vira
     * item duplicado nem redesenho. */
    private fun dedupeDiscovered(result: JSONArray): JSONArray {
        val seen = mutableSetOf<String>()
        val deduped = JSONArray()
        for (i in 0 until result.length()) {
            val tv = result.optJSONObject(i) ?: continue
            val key = tv.optString("ip").ifBlank {
                strOrNull(tv, "uuid") ?: ""
            }
            if (key.isNotBlank() && seen.add(key)) deduped.put(tv)
        }
        return deduped
    }

    private fun discoveredSignature(list: JSONArray): String =
        buildString {
            for (i in 0 until list.length()) {
                val tv = list.optJSONObject(i) ?: continue
                append(tv.optString("ip")).append('|')
                append(strOrNull(tv, "name") ?: "").append('|')
                append(strOrNull(tv, "system") ?: "").append('|')
                append(strOrNull(tv, "uuid") ?: "").append(';')
            }
        }

    private fun searchTvs() {
        if (searching) return
        searching = true
        setStatus(getString(R.string.status_searching_network))
        updateSearchButton()
        await(controller.discover(), { result ->
            searching = false
            val deduped = dedupeDiscovered(result)
            val mudouLista =
                discoveredSignature(deduped) != discoveredSignature(discovered)
            discovered = deduped
            var mudouNome = false
            // Descoberta também atualiza o nome real da TV salva,
            // sem apagar o nome escolhido no renomear local.
            saved?.let { current ->
                for (i in 0 until deduped.length()) {
                    val found = deduped.optJSONObject(i) ?: continue
                    if (found.optString("ip") != current.ip) continue
                    val realName = strOrNull(found, "name") ?: continue
                    if (realName != current.tvName) {
                        val updated = current.copy(tvName = realName)
                        saved = updated
                        TvStore.save(this, updated)
                        targetName = updated.displayName
                        targetTvName = realName
                        mudouNome = true
                    }
                }
            }
            setStatus(
                if (deduped.length() == 0) getString(R.string.status_no_tv_found_network)
                else getString(R.string.status_tap_tv_pair)
            )
            // Só redesenha se algo visível mudou. Busca que acha
            // as mesmas TVs termina sem tocar na tela.
            if (tab == Tab.HOME && (mudouLista || mudouNome)) {
                render()
            } else {
                updateSearchButton()
            }
        }, { message ->
            searching = false
            setStatus(message)
            updateSearchButton()
        })
    }

    private fun sendButton(name: String) {
        await(controller.button(name), {}, { onRequestError(it) })
    }


    /** Título de diálogo com X visível para fechar, padrão de
     * todos os apps: painel sobreposto nunca depende só de voltar
     * ou tocar fora. O X tem rótulo acessível Fechar. */
    private fun dialogTitle(text: String, onClose: () -> Unit): View =
        row().apply {
            setPadding(dp(20), dp(14), dp(10), dp(2))
            addView(title(text, 19f), LinearLayout.LayoutParams(0, wrap(), 1f))
            addView(Button(this@MainActivity).apply {
                this.text = "\u2715"
                contentDescription = getString(R.string.close)
                isAllCaps = false
                textSize = 15f
                setTextColor(MUTED)
                background = glass(radius = 999)
                minWidth = dp(44)
                minHeight = dp(44)
                setPadding(0, 0, 0, 0)
                setOnClickListener {
                    performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    onClose()
                }
            }, LinearLayout.LayoutParams(dp(44), dp(44)))
        }

    /** Renomear a TV salva. O nome fica só neste aparelho e tem
     * prioridade sobre o nome que a TV devolve; apagar o campo
     * volta a mostrar o nome da TV. Vale para qualquer marca. */
    private fun renameDialog(tv: SavedTv) {
        val field = editText(getString(R.string.rename_tv_hint), tv.customName ?: "", singleLine = true)
        lateinit var dialog: AlertDialog
        dialog = AlertDialog.Builder(this)
            .setCustomTitle(
                dialogTitle(getString(R.string.rename_tv_title)) { dialog.dismiss() }
            )
            .setMessage(
                getString(
                    R.string.rename_tv_message,
                    tv.tvName
                        ?: tv.tvModel?.let { getString(R.string.rename_model, it) }
                        ?: getString(R.string.rename_not_informed)
                )
            )
            .setView(field)
            .setPositiveButton(R.string.save) { _, _ ->
                val chosen = field.text.toString().trim()
                val updated = tv.copy(customName = chosen.ifEmpty { null })
                saved = updated
                TvStore.save(this, updated)
                targetName = updated.displayName
                render()
                toast(getString(R.string.toast_name_updated))
            }
            .setNegativeButton(R.string.cancel, null)
            .create()
        dialog.show()
    }

    private fun powerToggle() {
        val tv = saved
        if (connected) {
            await(controller.simple("turn_off"), {
                connected = false
                turnedOffByUser = true
                setStatus(getString(R.string.status_tv_off))
                render()
            })
            return
        }
        val macs = tv?.macs.orEmpty()
        if (tv == null || macs.isEmpty()) {
            toast(getString(R.string.toast_pair_tv_on_first))
            return
        }
        setStatus(getString(R.string.status_turning_on))
        await(controller.wake(macs, tv.ip), {
            handler.postDelayed({
                targetName = tv.displayName
                targetTvName = tv.tvName
                targetSystem = tv.system
                targetUuid = tv.uuid
                connectTo(
                    tv.ip, tv.clientKey, tv.certSha256, tv.system,
                    keepTab = true, retry = 0,
                )
            }, 4000)
        })
    }

    // ---------- atualização ----------

    private fun checkUpdateAutomatic() {
        if (UpdateChecker.checkedToday(this)) return
        Thread {
            val release = UpdateChecker.latest()
            UpdateChecker.markChecked(this)
            if (release != null &&
                UpdateChecker.isNewer(BuildConfig.VERSION_NAME, release.version)
            ) {
                runOnUiThread { offerUpdate(release) }
            }
        }.start()
    }

    private fun checkUpdateManual() {
        toast(getString(R.string.toast_checking_update))
        Thread {
            val release = UpdateChecker.latest()
            runOnUiThread {
                when {
                    release == null ->
                        toast(getString(R.string.toast_update_check_failed))
                    UpdateChecker.isNewer(BuildConfig.VERSION_NAME, release.version) ->
                        offerUpdate(release)
                    else -> toast(getString(R.string.toast_latest_version))
                }
            }
        }.start()
    }

    private fun offerUpdate(release: UpdateChecker.Release) {
        lateinit var dialog: AlertDialog
        dialog = AlertDialog.Builder(this)
            .setCustomTitle(
                dialogTitle(
                    getString(R.string.update_available_title, release.version)
                ) { dialog.dismiss() }
            )
            .setMessage(
                release.notes?.take(600)
                    ?: getString(R.string.update_download_prompt)
            )
            .setPositiveButton(R.string.download) { _, _ ->
                downloadUpdate(release)
            }
            .setNegativeButton(R.string.later, null)
            .create()
        dialog.show()
    }

    /** Download da atualização com progresso visível, erro com
     * motivo e tentar de novo, padrão de todos os apps. Fechar no
     * X durante o download cancela a espera na tela, o arquivo
     * parcial é descartado pelo núcleo do download. */
    private fun downloadUpdate(release: UpdateChecker.Release) {
        val percent = subtitle(getString(R.string.update_progress_unknown))
        val bar = ProgressBar(
            this, null, android.R.attr.progressBarStyleHorizontal
        ).apply {
            max = 100
            isIndeterminate = true
            layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
                setMargins(dp(4), dp(6), dp(4), dp(6))
            }
        }
        val body = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(6), dp(20), dp(10))
            addView(percent)
            addView(bar)
        }
        lateinit var dialog: AlertDialog
        dialog = AlertDialog.Builder(this)
            .setCustomTitle(
                dialogTitle(getString(R.string.update_downloading_title)) {
                    dialog.dismiss()
                }
            )
            .setView(body)
            .setCancelable(false)
            .create()
        dialog.show()
        Thread {
            val result = UpdateChecker.downloadApk(this, release) { value ->
                runOnUiThread {
                    if (value in 0..100) {
                        bar.isIndeterminate = false
                        bar.progress = value
                        percent.text =
                            getString(R.string.update_progress_percent, value)
                    }
                }
            }
            runOnUiThread {
                if (!dialog.isShowing) return@runOnUiThread
                dialog.dismiss()
                when (result) {
                    is UpdateChecker.DownloadResult.Success ->
                        ApkInstaller.installApk(this, result.file)
                    is UpdateChecker.DownloadResult.Failure ->
                        updateDownloadError(release, result)
                }
            }
        }.start()
    }

    private fun updateDownloadError(
        release: UpdateChecker.Release,
        failure: UpdateChecker.DownloadResult.Failure,
    ) {
        val reason = when (failure.reason) {
            UpdateChecker.DownloadError.NO_FILE ->
                getString(R.string.update_error_no_file)
            UpdateChecker.DownloadError.HTTP ->
                getString(R.string.update_error_http, failure.detail)
            UpdateChecker.DownloadError.INCOMPLETE ->
                getString(R.string.update_error_incomplete)
            UpdateChecker.DownloadError.NETWORK ->
                getString(R.string.update_error_network)
        }
        lateinit var dialog: AlertDialog
        dialog = AlertDialog.Builder(this)
            .setCustomTitle(
                dialogTitle(getString(R.string.update_download_error_title)) {
                    dialog.dismiss()
                }
            )
            .setMessage(reason)
            .setPositiveButton(R.string.retry) { _, _ ->
                downloadUpdate(release)
            }
            .setNegativeButton(R.string.close, null)
            .create()
        dialog.show()
    }

    // ---------- desenho ----------

    /** Tablet a partir de 600dp: trilho lateral e grade larga,
     * mesma identidade visual do celular. */
    private fun isTablet(): Boolean =
        resources.configuration.smallestScreenWidthDp >= 600

    /** Barra inteligente: só o que faz sentido no estado atual.
     * Sem TV conectada, só o Início, mesmo com TV salva
     * desconectada. Conectando ou conectada, as quatro telas
     * entram com animação. Desconectou em outra aba, o render
     * volta para o Início e a barra encolhe suave. */
    private fun visibleTabs(): List<Tab> =
        if (connected || connecting) {
            listOf(Tab.HOME, Tab.CONTROL, Tab.APPS, Tab.KEYBOARD)
        } else {
            listOf(Tab.HOME)
        }

    private fun render() {
        statusLabel = null
        val tabs = visibleTabs()
        if (tab !in tabs) tab = Tab.HOME
        // Animação de entrada só na primeira tela e na troca de
        // aba. Redesenho da mesma tela, como o fim de uma busca
        // ou um evento da TV, entra direto no estado final e
        // mantém a rolagem: nada de alpha zerado piscando.
        val trocouAba = lastRenderedTab != null && lastRenderedTab != tab
        val primeiraTela = lastRenderedTab == null
        val scrollY =
            if (trocouAba || primeiraTela) 0
            else contentScroll?.scrollY ?: 0
        val content = when (tab) {
            Tab.HOME -> homeTab()
            Tab.CONTROL -> controlTab()
            Tab.APPS -> appsTab()
            Tab.KEYBOARD -> keyboardTab()
        }
        if (primeiraTela || trocouAba) {
            // Transição suave de aba, sem atrasar a navegação.
            content.alpha = 0f
            content.translationX = dp(14).toFloat()
            content.animate().alpha(1f).translationX(0f)
                .setDuration(180).start()
        }
        lastRenderedTab = tab
        // Itens da barra animam só quando o conjunto muda, entrar
        // ou sair de contexto. Mesmo conjunto, barra nasce pronta.
        val bar = floatingBar(animateItems = lastVisibleTabs != tabs)
        lastVisibleTabs = tabs
        if (isTablet()) {
            val root = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                background = appBackground()
                setPadding(dp(12), dp(12), dp(12), dp(12))
            }
            root.addView(bar, LinearLayout.LayoutParams(dp(104), match()))
            root.addView(
                content,
                LinearLayout.LayoutParams(0, match(), 1f).apply {
                    setMargins(dp(12), 0, 0, 0)
                }
            )
            setContentView(root)
            restoreScroll(scrollY)
            return
        }
        val root = FrameLayout(this).apply {
            background = appBackground()
        }
        root.addView(
            content,
            FrameLayout.LayoutParams(match(), match())
        )
        // Barra flutuante igual à do Recomp: pílula solta das
        // bordas, sobre o conteúdo, com respiro embaixo das telas
        // para o último item ficar visível acima dela.
        val params = FrameLayout.LayoutParams(match(), wrap()).apply {
            gravity = Gravity.BOTTOM
            setMargins(dp(16), 0, dp(16), dp(16))
        }
        root.addView(bar, params)
        setContentView(root)
        restoreScroll(scrollY)
    }

    private fun restoreScroll(scrollY: Int) {
        if (scrollY <= 0) return
        val scroll = contentScroll ?: return
        scroll.post { scroll.scrollTo(0, scrollY) }
    }

    private fun floatingBar(animateItems: Boolean): View {
        keyboardDot = null
        keyboardBarButton = null
        val tablet = isTablet()
        val bar = LinearLayout(this).apply {
            orientation =
                if (tablet) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
            background = glass(radius = 999, fill = BAR_FILL)
            setPadding(dp(7), dp(7), dp(7), dp(7))
            elevation = dp(12).toFloat()
        }
        val itens = listOf(
            Triple("⌂", getString(R.string.tab_home), Tab.HOME),
            Triple("✥", getString(R.string.tab_control), Tab.CONTROL),
            Triple("▦", getString(R.string.tab_apps), Tab.APPS),
            Triple("⌨", getString(R.string.tab_keyboard), Tab.KEYBOARD),
        ).filter { it.third in visibleTabs() }
        itens.forEachIndexed { indice, (icon, label, target) ->
            val botao = barButton(icon, label, target)
            if (animateItems) {
                // Entrada suave de item novo da barra ao mudar de
                // contexto, nunca aparecendo de forma brusca.
                // Redesenho sem mudança de contexto não reanima.
                botao.alpha = 0f
                botao.translationY = dp(10).toFloat()
                botao.animate().alpha(1f).translationY(0f)
                    .setStartDelay(indice * 35L).setDuration(200).start()
            }
            val item: View = if (target == Tab.KEYBOARD) {
                // Ponto discreto de campo aberto na TV, sobre o
                // canto do botão, sem mudar o tamanho do item.
                keyboardBarButton = botao
                val dot = View(this).apply {
                    background = GradientDrawable().apply {
                        shape = GradientDrawable.OVAL
                        setColor(TEAL)
                    }
                }
                keyboardDot = dot
                FrameLayout(this).apply {
                    addView(botao, FrameLayout.LayoutParams(match(), wrap()))
                    addView(dot, FrameLayout.LayoutParams(dp(8), dp(8)).apply {
                        gravity = Gravity.TOP or Gravity.END
                        setMargins(0, dp(6), dp(10), 0)
                    })
                }
            } else {
                botao
            }
            if (target == Tab.KEYBOARD) updateKeyboardDot()
            bar.addView(
                item,
                if (tablet) {
                    LinearLayout.LayoutParams(match(), wrap()).apply {
                        setMargins(0, dp(2), 0, dp(2))
                    }
                } else {
                    weightParams(margin = 2)
                }
            )
        }
        return bar
    }

    private fun barButton(icon: String, label: String, target: Tab): Button {
        val selected = tab == target
        return Button(this).apply {
            text = "$icon\n$label"
            isAllCaps = false
            textSize = 11f
            typeface = Typeface.DEFAULT_BOLD
            setLineSpacing(0f, 1.15f)
            setTextColor(if (selected) ON_ACCENT else MUTED)
            background = if (selected) accentGradient(radius = 999)
            else glass(radius = 999, fill = Color.TRANSPARENT, stroke = false)
            minHeight = dp(52)
            setPadding(dp(4), dp(6), dp(4), dp(6))
            setOnClickListener {
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                val jaEstava = tab == target
                if (target != Tab.HOME && saved == null) {
                    toast(getString(R.string.toast_pair_tv_first))
                    tab = Tab.HOME
                } else {
                    tab = target
                }
                // Tocar na aba já aberta não redesenha: no Início
                // isso só dispara uma nova busca, sem piscar.
                if (!jaEstava) render()
                if (tab == Tab.HOME) searchTvs()
                if (tab == Tab.APPS && (apps == null || apps?.length() == 0)) refreshAppsAndInputs()
                if (tab == Tab.CONTROL) refreshVolume()
            }
        }
    }

    private fun header(): View {
        val row = row()
        val logo = TextView(this).apply {
            val text = SpannableString("Remo")
            text.setSpan(
                ForegroundColorSpan(TEAL), 0, 1,
                Spanned.SPAN_EXCLUSIVE_EXCLUSIVE
            )
            this.text = text
            textSize = 22f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(TEXT)
            letterSpacing = -0.02f
        }
        row.addView(logo, LinearLayout.LayoutParams(0, wrap(), 1f))
        row.addView(pill("v${BuildConfig.VERSION_NAME}", muted = true))
        return row
    }

    private fun hero(kicker: String, titleText: String, sub: String): View {
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = heroGradient()
            setPadding(dp(16), dp(16), dp(16), dp(16))
            layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
                setMargins(0, dp(14), 0, dp(12))
            }
        }
        card.addView(kickerText(kicker))
        card.addView(title(titleText, 24f))
        if (sub.isNotEmpty()) card.addView(subtitle(sub))
        statusLabel = statusText()
        card.addView(statusLabel)
        return card
    }

    private fun greeting(): String =
        when (Calendar.getInstance().get(Calendar.HOUR_OF_DAY)) {
            in 5..11 -> getString(R.string.greeting_morning)
            in 12..17 -> getString(R.string.greeting_afternoon)
            else -> getString(R.string.greeting_evening)
        }

    private fun homeTab(): View {
        val column = column()
        column.addView(header())
        column.addView(
            hero(
                getString(R.string.home_kicker), greeting(),
                getString(R.string.home_subtitle)
            )
        )

        saved?.let { tv ->
            val card = card()
            card.addView(sectionTitle(getString(R.string.saved_tv_section)))
            card.addView(title(tv.displayName, 20f))
            card.addView(
                subtitle(
                    getString(
                        if (connected) R.string.saved_tv_state_on
                        else R.string.saved_tv_state_off,
                        systemLabel(tv.system)
                    )
                )
            )
            val row = row()
            row.addView(button(getString(R.string.open_control), primary = true) {
                tab = Tab.CONTROL
                targetName = tv.displayName
                targetTvName = tv.tvName
                targetSystem = tv.system
                targetUuid = tv.uuid
                render()
                if (!connected) {
                    connectTo(tv.ip, tv.clientKey, tv.certSha256, tv.system)
                }
            }, weightParams())
            row.addView(button(getString(if (connected) R.string.turn_off else R.string.turn_on)) {
                powerToggle()
            }, weightParams())
            card.addView(row)
            if (tv.system == "samsung-tizen") {
                // Honestidade na tela: adaptador novo nasce sem
                // teste em TV real e o relatório copiável é o
                // caminho para validar com evidência.
                card.addView(subtitle(getString(R.string.untested_note)))
            }
            val secondRow = row()
            secondRow.addView(
                button(getString(R.string.rename)) { renameDialog(tv) },
                weightParams()
            )
            secondRow.addView(
                button(getString(R.string.copy_report)) {
                    copyConnectionReport(tv)
                },
                weightParams()
            )
            card.addView(secondRow)
            column.addView(card)
        }

        val found = card()
        found.addView(sectionTitle(getString(R.string.found_now_section)))
        found.addView(
            button(getString(if (searching) R.string.searching else R.string.search_tvs), primary = true) {
                searchTvs()
            }.also {
                searchButton = it
                it.isEnabled = !searching
            }
        )
        for (i in 0 until discovered.length()) {
            val tv = discovered.optJSONObject(i) ?: continue
            val realName = strOrNull(tv, "name")
            val ip = tv.optString("ip")
            val system = strOrNull(tv, "system") ?: "lg-webos"
            val name = realName
                ?: if (system == "samsung-tizen") "Samsung TV" else "LG TV"
            val line = row()
            val names = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
            }
            names.addView(title(name, 16f))
            names.addView(subtitle(getString(R.string.not_paired_yet, systemLabel(system))))
            if (system == "samsung-tizen") {
                names.addView(subtitle(getString(R.string.untested_note)))
            }
            line.addView(names, LinearLayout.LayoutParams(0, wrap(), 1f))
            line.addView(button(getString(R.string.pair), primary = true) {
                targetName = name
                targetTvName = realName
                targetSystem = system
                targetUuid = strOrNull(tv, "uuid")
                val same = saved?.takeIf { it.ip == ip }
                connectTo(ip, same?.clientKey, same?.certSha256, system)
            }, wrapParams())
            found.addView(line)
        }
        if (discovered.length() == 0) {
            // Referência guardada para esconder durante a busca
            // sem redesenhar a tela.
            val hint = subtitle(getString(R.string.no_tv_found_hint))
            hint.visibility = if (searching) View.GONE else View.VISIBLE
            emptyHint = hint
            found.addView(hint)
        } else {
            emptyHint = null
        }
        column.addView(found)

        val add = card()
        add.addView(sectionTitle(getString(R.string.add_by_ip_section)))
        val ipField = editText(getString(R.string.ip_example), ipText, singleLine = true)
        ipField.inputType = InputType.TYPE_CLASS_PHONE
        ipField.addTextChangedListener(simpleWatcher { ipText = it })
        add.addView(ipField)
        // Sem descoberta, quem usa diz o sistema da TV. Nome de
        // sistema é nome próprio, igual nos três idiomas.
        val systemRow = row()
        systemRow.addView(
            button("LG webOS", primary = ipSystem == "lg-webos") {
                ipSystem = "lg-webos"
                render()
            },
            weightParams()
        )
        systemRow.addView(
            button("Samsung Tizen", primary = ipSystem == "samsung-tizen") {
                ipSystem = "samsung-tizen"
                render()
            },
            weightParams()
        )
        add.addView(systemRow)
        if (ipSystem == "samsung-tizen") {
            add.addView(subtitle(getString(R.string.untested_note)))
        }
        add.addView(button(getString(R.string.pair_by_ip)) {
            val ip = ipText.trim()
            if (ip.isEmpty()) {
                toast(getString(R.string.toast_enter_tv_ip))
            } else {
                targetName =
                    if (ipSystem == "samsung-tizen") "Samsung TV" else "LG TV"
                targetTvName = null
                targetSystem = ipSystem
                targetUuid = null
                val same = saved?.takeIf { it.ip == ip && it.system == ipSystem }
                connectTo(ip, same?.clientKey, same?.certSha256, targetSystem)
            }
        })
        column.addView(add)

        val language = card()
        language.addView(sectionTitle(getString(R.string.language_section)))
        val languageRow = row()
        val choice = TvStore.languageChoice(this)
        fun languageButton(labelRes: Int, value: String?) {
            languageRow.addView(
                button(getString(labelRes), primary = choice == value) {
                    if (choice != value) {
                        TvStore.saveLanguage(this, value)
                        recreate()
                    }
                },
                weightParams()
            )
        }
        languageButton(R.string.language_system, null)
        languageButton(R.string.language_portuguese, "pt")
        languageButton(R.string.language_english, "en")
        languageButton(R.string.language_spanish, "es")
        language.addView(languageRow)
        column.addView(language)

        val footer = row()
        footer.addView(button(getString(R.string.check_update)) {
            checkUpdateManual()
        }, weightParams())
        footer.addView(button(getString(R.string.support_project)) {
            // Ko-fi só abre o navegador ao tocar, sem rastreador.
            startActivity(
                Intent(Intent.ACTION_VIEW, Uri.parse("https://ko-fi.com/harleynascimento"))
            )
        }, weightParams())
        column.addView(footer)
        column.addView(
            subtitle(getString(R.string.footer_version, BuildConfig.VERSION_NAME))
        )
        return scroll(column)
    }

    private fun tvHero(kicker: String): View =
        hero(
            kicker, saved?.displayName ?: targetName,
            getString(
                if (connected) R.string.tv_state_connected
                else R.string.tv_state_disconnected,
                systemLabel(saved?.system ?: targetSystem)
            )
        )

    private fun controlTab(): View {
        val column = column()
        column.addView(header())
        column.addView(tvHero(getString(R.string.control_kicker)))
        val top = row()
        top.addView(button(getString(R.string.home_button)) { sendButton("HOME") }, weightParams())
        top.addView(button(getString(R.string.back_button)) { sendButton("BACK") }, weightParams())
        top.addView(button(getString(R.string.menu_button)) { sendButton("MENU") }, weightParams())
        top.addView(button(getString(if (connected) R.string.turn_off else R.string.turn_on)) {
            powerToggle()
        }, weightParams())
        column.addView(top)

        val padCard = card()
        val dpad = GridLayout(this).apply {
            columnCount = 3
            rowCount = 3
        }
        fun cell(view: View?) {
            val params = GridLayout.LayoutParams(
                GridLayout.spec(GridLayout.UNDEFINED, 1f),
                GridLayout.spec(GridLayout.UNDEFINED, 1f)
            ).apply {
                width = 0
                height = dp(76)
                setMargins(dp(4), dp(4), dp(4), dp(4))
            }
            dpad.addView(view ?: View(this), params)
        }
        cell(null)
        cell(bigButton("▲") { sendButton("UP") })
        cell(null)
        cell(bigButton("◀") { sendButton("LEFT") })
        cell(bigButton("OK", primary = true) { sendButton("ENTER") })
        cell(bigButton("▶") { sendButton("RIGHT") })
        cell(null)
        cell(bigButton("▼") { sendButton("DOWN") })
        cell(null)
        padCard.addView(dpad)
        column.addView(padCard)

        val volumeCard = card()
        volumeCard.addView(sectionTitle(getString(R.string.volume_section)))
        val volumeRow = row()
        // Sem número e sem barra: com som externo por ARC a TV só
        // conta os toques e não lê o nível real do aparelho, como
        // a leitura na TV real mostrou com supportvolume falso.
        // Menos e mais dividem a linha e continuam mandando o
        // botão de sempre.
        volumeRow.addView(bigButton("−") {
            sendButton("VOLUMEDOWN")
            handler.postDelayed({ refreshVolume() }, 400)
        }, weightParams())
        volumeRow.addView(bigButton("+") {
            sendButton("VOLUMEUP")
            handler.postDelayed({ refreshVolume() }, 400)
        }, weightParams())
        volumeCard.addView(volumeRow)
        val second = row()
        second.addView(button(getString(if (muted) R.string.sound_on else R.string.mute)) {
            sendButton("MUTE")
            if ((saved?.system ?: targetSystem) == "samsung-tizen") {
                // Sem leitura de mudo neste canal, o rótulo alterna
                // com o toque, igual ao botão do controle.
                setMuted(!muted)
            } else {
                handler.postDelayed({ refreshVolume() }, 400)
            }
        }, weightParams())
        second.addView(button(getString(R.string.keyboard_button), primary = true) {
            tab = Tab.KEYBOARD
            render()
        }, weightParams())
        volumeCard.addView(second)
        column.addView(volumeCard)

        val mediaCard = card()
        mediaCard.addView(sectionTitle(getString(R.string.media_section)))
        val media = row()
        media.addView(button("|◀◀") { sendButton("REWIND") }, weightParams())
        media.addView(button("▶") { sendButton("PLAY") }, weightParams())
        media.addView(button("❚❚") { sendButton("PAUSE") }, weightParams())
        media.addView(button("■") { sendButton("STOP") }, weightParams())
        media.addView(button("▶▶|") { sendButton("FASTFORWARD") }, weightParams())
        mediaCard.addView(media)
        column.addView(mediaCard)
        return scroll(column)
    }

    private fun appsTab(): View {
        val column = column()
        column.addView(header())
        column.addView(tvHero(getString(R.string.inputs_apps_kicker)))

        val samsung = (saved?.system ?: targetSystem) == "samsung-tizen"
        val inputsCard = card()
        inputsCard.addView(sectionTitle(getString(R.string.inputs_section)))
        val entradas = inputs
        if (entradas == null) {
            inputsCard.addView(subtitle(getString(R.string.loading_inputs)))
        } else if (entradas.length() == 0) {
            inputsCard.addView(subtitle(getString(R.string.no_inputs_returned)))
        } else {
            // Linhas horizontais na mão, 3 por linha no celular
            // e 5 no tablet. GridLayout
            // programático deixou as células invisíveis na TV real
            // mesmo com a lista cheia, então saiu daqui.
            var i = 0
            while (i < entradas.length()) {
                val linha = row()
                linha.layoutParams = LinearLayout.LayoutParams(match(), wrap())
                var coluna = 0
                val porLinha = if (isTablet()) 5 else 3
                while (coluna < porLinha && i < entradas.length()) {
                    val input = entradas.optJSONObject(i)
                    i++
                    coluna++
                    if (input == null) {
                        linha.addView(View(this), weightParams())
                        continue
                    }
                    val id = input.optString("id")
                    val label = input.optString("label", id)
                    linha.addView(pillButton(label) {
                        await(controller.withField("switch_input", "id", id), {
                            toast(getString(R.string.toast_input, label))
                        })
                    }, weightParams())
                }
                while (coluna < porLinha) {
                    linha.addView(View(this), weightParams())
                    coluna++
                }
                inputsCard.addView(linha)
            }
        }
        // Samsung não lista entradas neste canal. Seção escondida
        // em vez de portas inventadas que a TV pode não ter.
        if (!samsung) column.addView(inputsCard)

        val appsCard = card()
        val header = row()
        header.addView(sectionTitle(getString(R.string.tv_apps_section)), weightParams())
        header.addView(button(getString(R.string.refresh)) { refreshAppsAndInputs() }, wrapParams())
        appsCard.addView(header)

        val lista = apps
        if (lista == null) {
            appsCard.addView(subtitle(getString(R.string.loading_apps)))
        } else if (lista.length() == 0) {
            appsCard.addView(
                subtitle(
                    getString(
                        if (samsung) R.string.no_apps_samsung
                        else R.string.no_apps_returned
                    )
                )
            )
        } else {
            // Linhas horizontais na mão, 4 por linha no celular
            // e 7 no tablet, mesmo motivo
            // das entradas: nada de GridLayout programático aqui.
            var i = 0
            while (i < lista.length()) {
              val linha = row()
              linha.layoutParams = LinearLayout.LayoutParams(match(), wrap())
              var coluna = 0
              val porLinha = if (isTablet()) 7 else 4
              while (coluna < porLinha && i < lista.length()) {
                val app = lista.optJSONObject(i)
                i++
                coluna++
                if (app == null) {
                    linha.addView(View(this), weightParams())
                    continue
                }
                val id = app.optString("id")
                val title = app.optString("title", id)
                val iconUrl = strOrNull(app, "icon")
                val cell = LinearLayout(this).apply {
                    orientation = LinearLayout.VERTICAL
                    gravity = Gravity.CENTER_HORIZONTAL
                    setPadding(dp(4), dp(8), dp(4), dp(8))
                    isClickable = true
                    isFocusable = true
                    setOnClickListener {
                        performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                        await(controller.withField("launch_app", "id", id), {
                            toast(getString(R.string.toast_opening_app, title))
                        })
                    }
                }
                val icon = ImageView(this).apply {
                    layoutParams = LinearLayout.LayoutParams(dp(52), dp(52))
                    scaleType = ImageView.ScaleType.CENTER_CROP
                    background = glass(radius = 16)
                    clipToOutline = true
                    tag = iconUrl
                }
                loadIcon(icon, iconUrl)
                cell.addView(icon)
                cell.addView(TextView(this).apply {
                    text = title
                    textSize = 11f
                    setTextColor(SUBTEXT)
                    gravity = Gravity.CENTER
                    maxLines = 2
                    setPadding(0, dp(5), 0, 0)
                })
                linha.addView(cell, weightParams())
              }
              while (coluna < porLinha) {
                linha.addView(View(this), weightParams())
                coluna++
              }
              appsCard.addView(linha)
            }
        }
        column.addView(appsCard)
        return scroll(column)
    }

    private fun keyboardTab(): View {
        val column = column()
        column.addView(header())
        column.addView(
            hero(
                getString(R.string.keyboard_kicker),
                getString(R.string.keyboard_title),
                getString(R.string.keyboard_subtitle)
            )
        )
        val card = card()
        val field = editText(getString(R.string.keyboard_hint), keyboardText, singleLine = false)
        field.minLines = 6
        field.gravity = Gravity.TOP
        field.addTextChangedListener(simpleWatcher { keyboardText = it })
        card.addView(field)
        card.addView(button(getString(R.string.paste_clipboard)) {
            val clipboard = getSystemService(Context.CLIPBOARD_SERVICE)
                as ClipboardManager
            val text = clipboard.primaryClip
                ?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)?.coerceToText(this)?.toString()
            if (text.isNullOrEmpty()) {
                toast(getString(R.string.toast_nothing_to_paste))
            } else {
                keyboardText = text
                field.setText(text)
                field.setSelection(text.length)
            }
        })
        card.addView(button(getString(R.string.send_to_tv), primary = true) {
            val text = keyboardText
            if (text.isEmpty()) {
                toast(getString(R.string.toast_type_or_paste_first))
            } else {
                await(controller.withField("ime_insert", "text", text), {
                    toast(getString(R.string.toast_text_sent))
                })
            }
        })
        val row = row()
        row.addView(button(getString(R.string.delete_on_tv)) {
            val count = keyboardText.length.coerceAtLeast(1)
            await(controller.withField("ime_delete", "count", count), {
                toast(getString(R.string.toast_deleted_on_tv))
            })
        }, weightParams())
        row.addView(button(getString(R.string.enter_button), primary = true) {
            await(controller.simple("ime_enter"), {
                toast(getString(R.string.toast_enter_sent))
            })
        }, weightParams())
        card.addView(row)
        column.addView(card)

        val how = card()
        how.addView(sectionTitle(getString(R.string.how_it_works_section)))
        how.addView(
            subtitle(
                getString(
                    if ((saved?.system ?: targetSystem) == "samsung-tizen") {
                        R.string.keyboard_how_samsung
                    } else {
                        R.string.how_it_works_text
                    }
                )
            )
        )
        column.addView(how)
        return scroll(column)
    }

    private fun loadIcon(view: ImageView, url: String?) {
        if (url.isNullOrBlank()) return
        iconCache.get(url)?.let {
            view.setImageBitmap(it)
            return
        }
        val alvo = dp(52)
        iconExecutor.execute {
            try {
                val c = URL(url).openConnection() as HttpURLConnection
                c.connectTimeout = 5000
                c.readTimeout = 5000
                val bytes = c.inputStream.use { it.readBytes() }
                c.disconnect()
                val bitmap = decodeIcon(bytes, alvo)
                if (bitmap != null) {
                    iconCache.put(url, bitmap)
                    runOnUiThread {
                        if (view.tag == url) view.setImageBitmap(bitmap)
                    }
                }
            } catch (_: Exception) {
            }
        }
    }

    /** Decodifica já reduzindo para perto do tamanho de exibição,
     * em vez de guardar o ícone da TV no tamanho cheio. */
    private fun decodeIcon(bytes: ByteArray, alvo: Int): Bitmap? {
        val limites = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, limites)
        if (limites.outWidth <= 0 || limites.outHeight <= 0) return null
        var amostra = 1
        while (limites.outWidth / (amostra * 2) >= alvo &&
            limites.outHeight / (amostra * 2) >= alvo
        ) {
            amostra *= 2
        }
        val opcoes = BitmapFactory.Options().apply { inSampleSize = amostra }
        val bruto = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opcoes)
            ?: return null
        if (bruto.width <= alvo && bruto.height <= alvo) return bruto
        val escala = alvo.toFloat() / maxOf(bruto.width, bruto.height)
        val largura = (bruto.width * escala).toInt().coerceAtLeast(1)
        val altura = (bruto.height * escala).toInt().coerceAtLeast(1)
        val reduzido = Bitmap.createScaledBitmap(bruto, largura, altura, true)
        if (reduzido !== bruto) bruto.recycle()
        return reduzido
    }

    // ---------- peças de interface ----------

    private fun dp(value: Int): Int =
        (value * resources.displayMetrics.density).toInt()

    private fun match() = ViewGroup.LayoutParams.MATCH_PARENT
    private fun wrap() = ViewGroup.LayoutParams.WRAP_CONTENT

    private fun weightParams(margin: Int = 4) =
        LinearLayout.LayoutParams(0, wrap(), 1f).apply {
            setMargins(dp(margin), dp(margin), dp(margin), dp(margin))
        }

    // Botão nasce com largura cheia para coluna vertical. Em linha
    // horizontal é obrigatório passar parâmetro, senão o primeiro
    // botão toma a linha inteira e empurra o resto para fora, como
    // aconteceu com o botão de aumentar volume na v0.1.5.
    private fun wrapParams(margin: Int = 4) =
        LinearLayout.LayoutParams(wrap(), wrap()).apply {
            setMargins(dp(margin), dp(margin), dp(margin), dp(margin))
        }

    private fun fixedParams(widthDp: Int, margin: Int = 4) =
        LinearLayout.LayoutParams(dp(widthDp), wrap()).apply {
            setMargins(dp(margin), dp(margin), dp(margin), dp(margin))
        }

    /** Fundo escuro azulado com brilho índigo no topo e
     * verde-azulado embaixo, como na prévia aprovada. */
    private fun appBackground(): LayerDrawable {
        val base = GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            intArrayOf(BG_TOP, BG_BOTTOM)
        )
        val glowTop = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            gradientType = GradientDrawable.RADIAL_GRADIENT
            gradientRadius = dp(340).toFloat()
            setGradientCenter(0.85f, 0f)
            colors = intArrayOf(GLOW_INDIGO, Color.TRANSPARENT)
        }
        val glowBottom = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            gradientType = GradientDrawable.RADIAL_GRADIENT
            gradientRadius = dp(300).toFloat()
            setGradientCenter(0.05f, 1f)
            colors = intArrayOf(GLOW_TEAL, Color.TRANSPARENT)
        }
        return LayerDrawable(arrayOf(base, glowTop, glowBottom))
    }

    private fun column() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        // Respiro embaixo para o último item ficar visível acima
        // da barra flutuante, lição do Recomp.
        setPadding(dp(16), dp(18), dp(16), dp(118))
    }

    private fun row() = LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }

    private fun scroll(content: View) = ScrollView(this).apply {
        isFillViewport = true
        addView(content)
        contentScroll = this
    }

    private fun card() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        background = glass(radius = 18)
        setPadding(dp(14), dp(12), dp(14), dp(12))
        layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
            setMargins(0, dp(6), 0, dp(6))
        }
    }

    /** Cartão de vidro: fundo branco bem transparente, borda clara. */
    private fun glass(
        radius: Int = 14,
        fill: Int = GLASS_FILL,
        stroke: Boolean = true,
    ) = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(radius).toFloat()
        setColor(fill)
        if (stroke) setStroke(dp(1), GLASS_STROKE)
    }

    private fun accentGradient(radius: Int = 14) = GradientDrawable(
        GradientDrawable.Orientation.LEFT_RIGHT,
        intArrayOf(TEAL, SKY)
    ).apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(radius).toFloat()
    }

    private fun heroGradient() = GradientDrawable(
        GradientDrawable.Orientation.TL_BR,
        intArrayOf(HERO_TEAL, HERO_INDIGO, GLASS_FILL)
    ).apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(20).toFloat()
        setStroke(dp(1), GLASS_STROKE)
    }

    private fun title(text: String, size: Float = 26f) = TextView(this).apply {
        this.text = text
        textSize = size
        setTextColor(TEXT)
        typeface = Typeface.DEFAULT_BOLD
        letterSpacing = -0.02f
        setPadding(0, dp(4), 0, dp(4))
    }

    private fun kickerText(text: String) = TextView(this).apply {
        this.text = text.uppercase()
        textSize = 11f
        setTextColor(TEAL_SOFT)
        typeface = Typeface.DEFAULT_BOLD
        letterSpacing = 0.14f
    }

    private fun sectionTitle(text: String) = TextView(this).apply {
        this.text = text.uppercase()
        textSize = 12f
        setTextColor(MUTED)
        typeface = Typeface.DEFAULT_BOLD
        letterSpacing = 0.12f
        setPadding(0, dp(6), 0, dp(8))
    }

    private fun subtitle(text: String) = TextView(this).apply {
        this.text = text
        textSize = 13f
        setTextColor(SUBTEXT)
        setPadding(0, dp(2), 0, dp(8))
    }

    private fun statusText() = TextView(this).apply {
        text = status
        textSize = 13f
        setTextColor(if (connected) GREEN else MUTED)
        setPadding(0, dp(2), 0, dp(2))
    }

    private fun pill(text: String, muted: Boolean = false) = TextView(this).apply {
        this.text = text
        textSize = 11f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(if (muted) MUTED else TEAL_SOFT)
        background = glass(radius = 999, fill = if (muted) GLASS_FILL else PILL_FILL)
        setPadding(dp(10), dp(4), dp(10), dp(4))
    }

    private fun button(
        text: String,
        primary: Boolean = false,
        onClick: () -> Unit,
    ) = Button(this).apply {
        this.text = text
        isAllCaps = false
        textSize = 14f
        typeface = if (primary) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
        setTextColor(if (primary) ON_ACCENT else TEXT)
        background = if (primary) accentGradient() else glass()
        minHeight = dp(48)
        setPadding(dp(12), dp(8), dp(12), dp(8))
        layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
            setMargins(dp(4), dp(4), dp(4), dp(4))
        }
        setOnClickListener {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
            onClick()
        }
    }

    private fun pillButton(text: String, onClick: () -> Unit) =
        button(text, onClick = onClick).apply {
            background = glass(radius = 999)
            minHeight = dp(44)
        }

    private fun bigButton(
        text: String,
        primary: Boolean = false,
        onClick: () -> Unit,
    ) = button(text, primary, onClick).apply {
        textSize = 20f
        typeface = Typeface.DEFAULT_BOLD
        minHeight = dp(64)
        background = if (primary) accentGradient(radius = 16)
        else glass(radius = 16)
    }

    private fun editText(hint: String, value: String, singleLine: Boolean) =
        EditText(this).apply {
            this.hint = hint
            setText(value)
            setSelection(value.length)
            setSingleLine(singleLine)
            textSize = 16f
            setTextColor(TEXT)
            setHintTextColor(MUTED)
            background = glass(radius = 16, fill = FIELD_FILL)
            setPadding(dp(14), dp(12), dp(14), dp(12))
            layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
                setMargins(dp(4), dp(6), dp(4), dp(6))
            }
        }

    private fun simpleWatcher(onChange: (String) -> Unit) =
        object : android.text.TextWatcher {
            override fun beforeTextChanged(
                s: CharSequence?, start: Int, count: Int, after: Int,
            ) {
            }

            override fun onTextChanged(
                s: CharSequence?, start: Int, before: Int, count: Int,
            ) {
                onChange(s?.toString() ?: "")
            }

            override fun afterTextChanged(s: android.text.Editable?) {}
        }

    private fun setStatus(text: String) {
        status = text
        statusLabel?.apply {
            this.text = text
            setTextColor(if (connected) GREEN else MUTED)
        }
    }

    private fun toast(text: String) {
        Toast.makeText(this, text, Toast.LENGTH_SHORT).show()
    }

    private fun strOrNull(json: JSONObject, key: String): String? {
        if (!json.has(key) || json.isNull(key)) return null
        return json.optString(key).takeIf { it.isNotBlank() && it != "null" }
    }

    companion object {
        private val BG_TOP = Color.parseColor("#0B1020")
        private val BG_BOTTOM = Color.parseColor("#070A14")
        private val GLOW_INDIGO = Color.parseColor("#552B3A6B")
        private val GLOW_TEAL = Color.parseColor("#44123A4A")
        private val GLASS_FILL = Color.parseColor("#14FFFFFF")
        private val GLASS_STROKE = Color.parseColor("#24FFFFFF")
        private val BAR_FILL = Color.parseColor("#D912182C")
        private val FIELD_FILL = Color.parseColor("#4D000000")
        private val TRACK = Color.parseColor("#1FFFFFFF")
        private val PILL_FILL = Color.parseColor("#245EEAD4")
        private val HERO_TEAL = Color.parseColor("#335EEAD4")
        private val HERO_INDIGO = Color.parseColor("#386366F1")
        private val TEAL = Color.parseColor("#5EEAD4")
        private val TEAL_SOFT = Color.parseColor("#8BE9D8")
        private val SKY = Color.parseColor("#38BDF8")
        private val ON_ACCENT = Color.parseColor("#06251F")
        private val TEXT = Color.parseColor("#EEF2FF")
        private val SUBTEXT = Color.parseColor("#B9C4E2")
        private val MUTED = Color.parseColor("#93A4C7")
        private val GREEN = Color.parseColor("#34D399")
    }
}
