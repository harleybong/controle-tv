package app.controletv

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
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
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.util.Calendar
import java.util.concurrent.Executors
import java.util.concurrent.Future

/**
 * Telas do TVRemoteFree, na interface aprovada inspirada no
 * Nightjar: fundo escuro azulado com brilho nos cantos, cartões de
 * vidro, destaque em degradê verde-água para azul e navegação em
 * barra flutuante igual à do Recomp, pílula solta das bordas com
 * ícone e nome. Quatro telas: Início, Controle, Apps e Teclado.
 * Com TV salva o app abre direto no Controle dela, pulando o
 * Início, que continua a um toque na barra.
 */
class MainActivity : Activity() {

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
    private var status = "Procurando a TV"
    private var volume: Int? = null
    private var muted = false
    private var discovered = JSONArray()
    private var searching = false
    private var apps: JSONArray? = null
    private var inputs: JSONArray? = null
    private var keyboardText = ""
    private var ipText = ""
    private var targetName = "LG TV"
    /** Nome real vindo da descoberta, para gravar ao parear. */
    private var targetTvName: String? = null
    private var targetSystem = "lg-webos"
    private var targetUuid: String? = null

    private var statusLabel: TextView? = null
    private var volumeLabel: TextView? = null
    private var volumeFill: View? = null
    private var volumeTrack: FrameLayout? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        controller = TvController(this) { event ->
            runOnUiThread { onTvEvent(event) }
        }
        saved = TvStore.saved(this)
        if (!controller.coreAvailable) {
            status = "Núcleo Rust indisponível neste APK"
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
            status = "Conectando em ${tv.displayName}"
            render()
            connectTo(tv.ip, tv.clientKey, tv.certSha256, tv.system)
        } else {
            tab = Tab.HOME
            status = "Nenhuma TV salva ainda"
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
        // TV, que abre a aba Teclado pelo caminho de sempre.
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
     * núcleo e na TV. Morta de qualquer lado, reconecta. */
    private fun verifyConnection() {
        await(controller.simple("status"), { result ->
            if (!result.optBoolean("connected", false)) {
                connected = false
                reconnectSaved()
            } else {
                await(controller.simple("get_volume"), { volumeResult ->
                    volume = volumeResult.optInt("volume", -1)
                        .takeIf { it >= 0 }
                    muted = volumeResult.optBoolean("muted", false)
                    updateVolumeLabel()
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
        setStatus("Reconectando em ${tv.displayName}")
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
                setStatus("Aceite o pareamento na tela da TV")
                toast("Aceite o pareamento na tela da TV")
            }
            "connected" -> {
                connected = true
                setStatus("Conectado")
            }
            "disconnected" -> {
                if (connected) setStatus("Conexão com a TV caiu")
                connected = false
            }
            else -> {
                val payload = event.optJSONObject("payload") ?: return
                if (payload.has("volume") || payload.has("volumeStatus")) {
                    volume = payload.optInt("volume", volume ?: -1)
                        .takeIf { it >= 0 } ?: volume
                    muted = payload.optBoolean("muted", muted)
                    updateVolumeLabel()
                }
                val widget = payload.optJSONObject("currentWidget")
                if (widget != null && widget.optBoolean("focus")) {
                    if (tab != Tab.KEYBOARD && saved != null) {
                        tab = Tab.KEYBOARD
                        render()
                        toast("Campo de texto aberto na TV")
                    }
                }
            }
        }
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
                val message = e.cause?.message ?: e.message ?: "erro sem detalhe"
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
        if (retry < 0) setStatus("Conectando em $targetName")
        await(controller.connect(ip, clientKey, certSha256, system), { info ->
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
            setStatus("Conectado")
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
                setStatus("Reconectando em $targetName")
                render()
                handler.postDelayed({
                    if (foreground && !connected) reconnectSaved(retry + 1)
                }, 2000)
            } else {
                setStatus(message)
                render()
            }
        })
    }

    private fun subscribeState() {
        await(controller.withField("subscribe", "uri", "ssap://audio/getVolume"), {})
        await(controller.simple("ime_subscribe"), {})
    }

    private fun refreshVolume() {
        await(controller.simple("get_volume"), { result ->
            volume = result.optInt("volume", -1).takeIf { it >= 0 }
            muted = result.optBoolean("muted", false)
            updateVolumeLabel()
        }, {})
    }

    // Erro de requisição aparece na tela. Se foi queda de conexão,
    // o estado vira desconectado em vez de fingir que está tudo bem.
    private fun onRequestError(message: String) {
        toast(message)
        if (message.contains("caiu") || message.contains("não respondeu") ||
            message.contains("sem conexão") || message.contains("falha ao enviar")
        ) {
            connected = false
            setStatus("Desconectado")
            render()
        }
    }

    private fun refreshAppsAndInputs() {
        await(controller.listApps(), { result ->
            apps = result
            if (tab == Tab.APPS) render()
        }, { onRequestError(it) })
        await(controller.listInputs(), { result ->
            inputs = result
            if (tab == Tab.APPS) render()
        }, { onRequestError(it) })
    }

    private fun searchTvs() {
        if (searching) return
        searching = true
        setStatus("Buscando TVs na rede")
        if (tab == Tab.HOME) render()
        await(controller.discover(), { result ->
            searching = false
            discovered = result
            // Descoberta também atualiza o nome real da TV salva,
            // sem apagar o nome escolhido no renomear local.
            saved?.let { current ->
                for (i in 0 until result.length()) {
                    val found = result.optJSONObject(i) ?: continue
                    if (found.optString("ip") != current.ip) continue
                    val realName = strOrNull(found, "name") ?: continue
                    if (realName != current.tvName) {
                        val updated = current.copy(tvName = realName)
                        saved = updated
                        TvStore.save(this, updated)
                        targetName = updated.displayName
                        targetTvName = realName
                    }
                }
            }
            setStatus(
                if (result.length() == 0) "Nenhuma TV encontrada na rede"
                else "Toque numa TV para parear"
            )
            if (tab == Tab.HOME) render()
        }, { message ->
            searching = false
            setStatus(message)
            if (tab == Tab.HOME) render()
        })
    }

    private fun sendButton(name: String) {
        await(controller.button(name), {}, { onRequestError(it) })
    }

    /** Renomear a TV salva. O nome fica só neste aparelho e tem
     * prioridade sobre o nome que a TV devolve; apagar o campo
     * volta a mostrar o nome da TV. Vale para qualquer marca. */
    private fun renameDialog(tv: SavedTv) {
        val field = editText("Nome da TV", tv.customName ?: "", singleLine = true)
        AlertDialog.Builder(this)
            .setTitle("Renomear TV")
            .setMessage(
                "Nome na TV: " + (tv.tvName
                    ?: tv.tvModel?.let { "modelo $it" }
                    ?: "não informado") +
                    ". Deixe vazio para usar o nome da TV."
            )
            .setView(field)
            .setPositiveButton("Salvar") { _, _ ->
                val chosen = field.text.toString().trim()
                val updated = tv.copy(customName = chosen.ifEmpty { null })
                saved = updated
                TvStore.save(this, updated)
                targetName = updated.displayName
                render()
                toast("Nome atualizado")
            }
            .setNegativeButton("Cancelar", null)
            .show()
    }

    private fun powerToggle() {
        val tv = saved
        if (connected) {
            await(controller.simple("turn_off"), {
                connected = false
                turnedOffByUser = true
                setStatus("TV desligada")
                render()
            })
            return
        }
        val macs = tv?.macs.orEmpty()
        if (tv == null || macs.isEmpty()) {
            toast("Pareie com a TV ligada primeiro, para aprender o endereço dela")
            return
        }
        setStatus("Ligando a TV")
        await(controller.wake(macs, tv.ip), {
            handler.postDelayed({
                targetName = tv.displayName
                targetTvName = tv.tvName
                targetSystem = tv.system
                targetUuid = tv.uuid
                connectTo(tv.ip, tv.clientKey, tv.certSha256, tv.system)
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
        toast("Verificando atualização")
        Thread {
            val release = UpdateChecker.latest()
            runOnUiThread {
                when {
                    release == null ->
                        toast("Não consegui verificar agora")
                    UpdateChecker.isNewer(BuildConfig.VERSION_NAME, release.version) ->
                        offerUpdate(release)
                    else -> toast("Você já está na versão mais recente")
                }
            }
        }.start()
    }

    private fun offerUpdate(release: UpdateChecker.Release) {
        AlertDialog.Builder(this)
            .setTitle("Atualização ${release.version} disponível")
            .setMessage(
                release.notes?.take(600)
                    ?: "Baixar e abrir o instalador do sistema?"
            )
            .setPositiveButton("Baixar") { _, _ ->
                toast("Baixando atualização")
                Thread {
                    val file = UpdateChecker.downloadApk(this, release)
                    runOnUiThread {
                        if (file == null) {
                            toast("Download da atualização falhou")
                        } else {
                            ApkInstaller.installApk(this, file)
                        }
                    }
                }.start()
            }
            .setNegativeButton("Depois", null)
            .show()
    }

    // ---------- desenho ----------

    private fun render() {
        statusLabel = null
        volumeLabel = null
        volumeFill = null
        volumeTrack = null
        val root = FrameLayout(this).apply {
            background = appBackground()
        }
        val content = when (tab) {
            Tab.HOME -> homeTab()
            Tab.CONTROL -> controlTab()
            Tab.APPS -> appsTab()
            Tab.KEYBOARD -> keyboardTab()
        }
        root.addView(
            content,
            FrameLayout.LayoutParams(match(), match())
        )
        // Barra flutuante igual à do Recomp: pílula solta das
        // bordas, sobre o conteúdo, com respiro embaixo das telas
        // para o último item ficar visível acima dela.
        val bar = floatingBar()
        val params = FrameLayout.LayoutParams(match(), wrap()).apply {
            gravity = Gravity.BOTTOM
            setMargins(dp(16), 0, dp(16), dp(16))
        }
        root.addView(bar, params)
        setContentView(root)
    }

    private fun floatingBar(): View {
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            background = glass(radius = 999, fill = BAR_FILL)
            setPadding(dp(7), dp(7), dp(7), dp(7))
            elevation = dp(12).toFloat()
        }
        bar.addView(barButton("⌂", "Início", Tab.HOME), weightParams(margin = 2))
        bar.addView(barButton("✥", "Controle", Tab.CONTROL), weightParams(margin = 2))
        bar.addView(barButton("▦", "Apps", Tab.APPS), weightParams(margin = 2))
        bar.addView(barButton("⌨", "Teclado", Tab.KEYBOARD), weightParams(margin = 2))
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
                if (target != Tab.HOME && saved == null) {
                    toast("Pareie uma TV primeiro")
                    tab = Tab.HOME
                } else {
                    tab = target
                }
                render()
                if (tab == Tab.HOME) searchTvs()
                if (tab == Tab.APPS && (apps == null || apps?.length() == 0)) refreshAppsAndInputs()
                if (tab == Tab.CONTROL) refreshVolume()
            }
        }
    }

    private fun header(): View {
        val row = row()
        val logo = TextView(this).apply {
            val text = SpannableString("TVRemoteFree")
            text.setSpan(
                ForegroundColorSpan(TEAL), 8, text.length,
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
            in 5..11 -> "Bom dia"
            in 12..17 -> "Boa tarde"
            else -> "Boa noite"
        }

    private fun homeTab(): View {
        val column = column()
        column.addView(header())
        column.addView(
            hero(
                "Suas TVs", greeting(),
                "Só rede local. Sem conta, sem nuvem."
            )
        )

        saved?.let { tv ->
            val card = card()
            card.addView(sectionTitle("TV salva"))
            card.addView(title(tv.displayName, 20f))
            card.addView(
                subtitle(
                    "${systemLabel(tv.system)} · pareada · " +
                        if (connected) "ligada" else "desconectada"
                )
            )
            val row = row()
            row.addView(button("Abrir controle", primary = true) {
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
            row.addView(button(if (connected) "Desligar" else "Ligar") {
                powerToggle()
            }, weightParams())
            card.addView(row)
            card.addView(button("Renomear") { renameDialog(tv) })
            column.addView(card)
        }

        val found = card()
        found.addView(sectionTitle("Encontradas agora"))
        found.addView(
            button(if (searching) "Buscando" else "Buscar TVs", primary = true) {
                searchTvs()
            }
        )
        for (i in 0 until discovered.length()) {
            val tv = discovered.optJSONObject(i) ?: continue
            val realName = strOrNull(tv, "name")
            val name = realName ?: "LG TV"
            val ip = tv.optString("ip")
            val system = strOrNull(tv, "system") ?: "lg-webos"
            val line = row()
            val names = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
            }
            names.addView(title(name, 16f))
            names.addView(subtitle("${systemLabel(system)} · ainda não pareada"))
            line.addView(names, LinearLayout.LayoutParams(0, wrap(), 1f))
            line.addView(button("Parear", primary = true) {
                targetName = name
                targetTvName = realName
                targetSystem = system
                targetUuid = strOrNull(tv, "uuid")
                val same = saved?.takeIf { it.ip == ip }
                connectTo(ip, same?.clientKey, same?.certSha256, system)
            }, wrapParams())
            found.addView(line)
        }
        if (!searching && discovered.length() == 0) {
            found.addView(
                subtitle("Nenhuma TV encontrada ainda. Confira se ela está ligada e na mesma rede.")
            )
        }
        column.addView(found)

        val add = card()
        add.addView(sectionTitle("Adicionar pelo IP"))
        val ipField = editText("Exemplo: 192.168.0.10", ipText, singleLine = true)
        ipField.inputType = InputType.TYPE_CLASS_PHONE
        ipField.addTextChangedListener(simpleWatcher { ipText = it })
        add.addView(ipField)
        add.addView(button("Parear pelo IP") {
            val ip = ipText.trim()
            if (ip.isEmpty()) {
                toast("Digite o IP da TV")
            } else {
                targetName = "LG TV"
                targetTvName = null
                targetSystem = "lg-webos"
                targetUuid = null
                val same = saved?.takeIf { it.ip == ip }
                connectTo(ip, same?.clientKey, same?.certSha256, targetSystem)
            }
        })
        column.addView(add)

        val footer = row()
        footer.addView(button("Verificar atualização") {
            checkUpdateManual()
        }, weightParams())
        footer.addView(button("Apoie o projeto") {
            // Ko-fi só abre o navegador ao tocar, sem rastreador.
            startActivity(
                Intent(Intent.ACTION_VIEW, Uri.parse("https://ko-fi.com/harleynascimento"))
            )
        }, weightParams())
        column.addView(footer)
        column.addView(
            subtitle("Versão ${BuildConfig.VERSION_NAME} · só rede local, sem conta e sem anúncio")
        )
        return scroll(column)
    }

    private fun tvHero(kicker: String): View =
        hero(
            kicker, saved?.displayName ?: targetName,
            systemLabel(saved?.system ?: targetSystem) +
                if (connected) " · conectada" else " · desconectada"
        )

    private fun controlTab(): View {
        val column = column()
        column.addView(header())
        column.addView(tvHero("Controle"))
        val top = row()
        top.addView(button("Home") { sendButton("HOME") }, weightParams())
        top.addView(button("Voltar") { sendButton("BACK") }, weightParams())
        top.addView(button("Menu") { sendButton("MENU") }, weightParams())
        top.addView(button(if (connected) "Desligar" else "Ligar") {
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
        volumeCard.addView(sectionTitle("Volume"))
        val volumeRow = row()
        volumeRow.addView(bigButton("−") {
            sendButton("VOLUMEDOWN")
            handler.postDelayed({ refreshVolume() }, 400)
        }, fixedParams(64))
        val track = FrameLayout(this).apply {
            background = glass(radius = 999, fill = TRACK, stroke = false)
        }
        val fill = View(this).apply {
            background = accentGradient(radius = 999)
        }
        track.addView(
            fill,
            FrameLayout.LayoutParams(0, dp(8))
        )
        volumeTrack = track
        volumeFill = fill
        volumeRow.addView(
            track,
            LinearLayout.LayoutParams(0, dp(8), 1f).apply {
                setMargins(dp(10), 0, dp(10), 0)
            }
        )
        volumeLabel = title(volume?.toString() ?: "-", 22f).apply {
            gravity = Gravity.CENTER
            minWidth = dp(40)
        }
        volumeRow.addView(volumeLabel, fixedParams(48))
        volumeRow.addView(bigButton("+") {
            sendButton("VOLUMEUP")
            handler.postDelayed({ refreshVolume() }, 400)
        }, fixedParams(64))
        volumeCard.addView(volumeRow)
        val second = row()
        second.addView(button(if (muted) "Som ligado" else "Mudo") {
            sendButton("MUTE")
            handler.postDelayed({ refreshVolume() }, 400)
        }, weightParams())
        second.addView(button("Teclado", primary = true) {
            tab = Tab.KEYBOARD
            render()
        }, weightParams())
        volumeCard.addView(second)
        column.addView(volumeCard)
        updateVolumeLabel()

        val mediaCard = card()
        mediaCard.addView(sectionTitle("Mídia"))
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
        column.addView(tvHero("Entradas e apps"))

        val inputsCard = card()
        inputsCard.addView(sectionTitle("Entradas"))
        val entradas = inputs
        if (entradas == null) {
            inputsCard.addView(subtitle("Carregando entradas"))
        } else if (entradas.length() == 0) {
            inputsCard.addView(subtitle("A TV não devolveu entradas. Toque em Atualizar."))
        } else {
            // Linhas horizontais na mão, 3 por linha. GridLayout
            // programático deixou as células invisíveis na TV real
            // mesmo com a lista cheia, então saiu daqui.
            var i = 0
            while (i < entradas.length()) {
                val linha = row()
                linha.layoutParams = LinearLayout.LayoutParams(match(), wrap())
                var coluna = 0
                while (coluna < 3 && i < entradas.length()) {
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
                            toast("Entrada $label")
                        })
                    }, weightParams())
                }
                while (coluna < 3) {
                    linha.addView(View(this), weightParams())
                    coluna++
                }
                inputsCard.addView(linha)
            }
        }
        column.addView(inputsCard)

        val appsCard = card()
        val header = row()
        header.addView(sectionTitle("Apps da TV"), weightParams())
        header.addView(button("Atualizar") { refreshAppsAndInputs() }, wrapParams())
        appsCard.addView(header)

        val lista = apps
        if (lista == null) {
            appsCard.addView(subtitle("Carregando apps"))
        } else if (lista.length() == 0) {
            appsCard.addView(subtitle("A TV não devolveu apps. Toque em Atualizar."))
        } else {
            // Linhas horizontais na mão, 4 por linha, mesmo motivo
            // das entradas: nada de GridLayout programático aqui.
            var i = 0
            while (i < lista.length()) {
              val linha = row()
              linha.layoutParams = LinearLayout.LayoutParams(match(), wrap())
              var coluna = 0
              while (coluna < 4 && i < lista.length()) {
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
                            toast("Abrindo $title")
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
              while (coluna < 4) {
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
                "Teclado", "Escrever na TV",
                "Cole o texto aqui e ele entra no campo aberto."
            )
        )
        val card = card()
        val field = editText("Cole ou digite aqui...", keyboardText, singleLine = false)
        field.minLines = 6
        field.gravity = Gravity.TOP
        field.addTextChangedListener(simpleWatcher { keyboardText = it })
        card.addView(field)
        card.addView(button("Colar da área de transferência") {
            val clipboard = getSystemService(Context.CLIPBOARD_SERVICE)
                as ClipboardManager
            val text = clipboard.primaryClip
                ?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)?.coerceToText(this)?.toString()
            if (text.isNullOrEmpty()) {
                toast("Nada copiado para colar")
            } else {
                keyboardText = text
                field.setText(text)
                field.setSelection(text.length)
            }
        })
        card.addView(button("Enviar para a TV", primary = true) {
            val text = keyboardText
            if (text.isEmpty()) {
                toast("Digite ou cole um texto primeiro")
            } else {
                await(controller.withField("ime_insert", "text", text), {
                    toast("Texto enviado para a TV")
                })
            }
        })
        val row = row()
        row.addView(button("Apagar na TV") {
            val count = keyboardText.length.coerceAtLeast(1)
            await(controller.withField("ime_delete", "count", count), {
                toast("Apagado na TV")
            })
        }, weightParams())
        row.addView(button("Enter", primary = true) {
            await(controller.simple("ime_enter"), {
                toast("Enter enviado")
            })
        }, weightParams())
        card.addView(row)
        column.addView(card)

        val how = card()
        how.addView(sectionTitle("Como funciona"))
        how.addView(
            subtitle(
                "Quando um campo de texto abre na TV, esta tela abre " +
                    "sozinha. Na LG o texto entra de uma vez; nas outras " +
                    "marcas, do jeito que cada TV permite."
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

    private fun updateVolumeLabel() {
        volumeLabel?.text = volume?.toString() ?: "-"
        val track = volumeTrack ?: return
        val fill = volumeFill ?: return
        track.post {
            val fraction = (volume ?: 0).coerceIn(0, 100) / 100f
            fill.layoutParams = FrameLayout.LayoutParams(
                (track.width * fraction).toInt(), dp(8)
            )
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
