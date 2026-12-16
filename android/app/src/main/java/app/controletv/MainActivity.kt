package app.controletv

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.EditText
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
import java.util.concurrent.Executors
import java.util.concurrent.Future

/**
 * Telas do Controle TV, no espírito das prévias aprovadas: tema
 * escuro, hub de seleção e três abas, Controle, Apps e HDMI e
 * Teclado. Com TV salva o app abre direto nela, pulando o hub. O
 * hub continua acessível pelo botão Trocar TV, com a TV salva no
 * topo, TVs encontradas na rede, busca automática e adicionar pelo
 * IP como reserva.
 */
class MainActivity : Activity() {

    private enum class Screen { HUB, REMOTE }
    private enum class Tab { CONTROL, APPS, KEYBOARD }

    private val handler = Handler(Looper.getMainLooper())
    private val iconExecutor = Executors.newFixedThreadPool(4)
    private val iconCache = mutableMapOf<String, Bitmap>()

    private lateinit var controller: TvController
    private var screen = Screen.HUB
    private var tab = Tab.CONTROL
    private var saved: SavedTv? = null
    private var connected = false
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
    private var targetUuid: String? = null

    private var statusLabel: TextView? = null
    private var volumeLabel: TextView? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        controller = TvController(this) { event ->
            runOnUiThread { onTvEvent(event) }
        }
        controller.startEvents()
        saved = TvStore.saved(this)
        if (!controller.coreAvailable) {
            status = "Núcleo Rust indisponível neste APK"
            screen = Screen.HUB
            render()
            return
        }
        val tv = saved
        if (tv != null) {
            // Decisão aprovada: abre direto na TV salva, pulando o hub.
            screen = Screen.REMOTE
            targetName = tv.name
            targetUuid = tv.uuid
            status = "Conectando em ${tv.name}"
            render()
            connectTo(tv.ip, tv.clientKey, tv.certSha256)
        } else {
            screen = Screen.HUB
            status = "Nenhuma TV salva ainda"
            render()
            searchTvs()
        }
        checkUpdateAutomatic()
    }

    override fun onDestroy() {
        if (::controller.isInitialized) controller.close()
        iconExecutor.shutdown()
        super.onDestroy()
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        when {
            screen == Screen.REMOTE -> {
                screen = Screen.HUB
                render()
            }
            saved != null -> {
                screen = Screen.REMOTE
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
                    if (screen == Screen.REMOTE && tab != Tab.KEYBOARD) {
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

    private fun connectTo(ip: String, clientKey: String?, certSha256: String?) {
        setStatus("Conectando em $targetName")
        await(controller.connect(ip, clientKey, certSha256), { info ->
            connected = true
            val hello = info.optJSONObject("hello")
            val tv = SavedTv(
                name = targetName,
                ip = ip,
                clientKey = strOrNull(info, "client_key") ?: clientKey,
                certSha256 = strOrNull(info, "cert_sha256") ?: certSha256,
                macWifi = strOrNull(info, "mac_wifi") ?: saved?.macWifi,
                macWired = strOrNull(info, "mac_wired") ?: saved?.macWired,
                uuid = targetUuid
                    ?: hello?.let { strOrNull(it, "deviceUUID") }
                    ?: saved?.uuid,
            )
            saved = tv
            TvStore.save(this, tv)
            screen = Screen.REMOTE
            setStatus("Conectado")
            render()
            subscribeState()
            refreshVolume()
            refreshAppsAndInputs()
        }, { message ->
            connected = false
            setStatus(message)
            render()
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

    private fun refreshAppsAndInputs() {
        await(controller.listApps(), { result ->
            apps = result
            if (screen == Screen.REMOTE && tab == Tab.APPS) render()
        }, {})
        await(controller.listInputs(), { result ->
            inputs = result
            if (screen == Screen.REMOTE && tab == Tab.APPS) render()
        }, {})
    }

    private fun searchTvs() {
        if (searching) return
        searching = true
        setStatus("Buscando TVs na rede")
        if (screen == Screen.HUB) render()
        await(controller.discover(), { result ->
            searching = false
            discovered = result
            setStatus(
                if (result.length() == 0) "Nenhuma TV encontrada na rede"
                else "Toque numa TV para parear"
            )
            if (screen == Screen.HUB) render()
        }, { message ->
            searching = false
            setStatus(message)
            if (screen == Screen.HUB) render()
        })
    }

    private fun sendButton(name: String) {
        await(controller.button(name), {}, { toast(it) })
    }

    private fun powerToggle() {
        val tv = saved
        if (connected) {
            await(controller.simple("turn_off"), {
                connected = false
                setStatus("TV desligada")
                render()
            })
            return
        }
        val mac = tv?.mac
        if (tv == null || mac == null) {
            toast("Pareie com a TV ligada primeiro, para aprender o endereço dela")
            return
        }
        setStatus("Ligando a TV")
        await(controller.wake(mac), {
            handler.postDelayed({
                targetName = tv.name
                targetUuid = tv.uuid
                connectTo(tv.ip, tv.clientKey, tv.certSha256)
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
        setContentView(
            when (screen) {
                Screen.HUB -> hubView()
                Screen.REMOTE -> remoteView()
            }
        )
    }

    private fun hubView(): View {
        val column = column()
        column.addView(title("Controle TV"))
        column.addView(subtitle("Escolha a TV. Com TV salva, o app abre direto nela."))
        statusLabel = statusText()
        column.addView(statusLabel)

        saved?.let { tv ->
            column.addView(sectionTitle("TV salva"))
            val card = card()
            card.addView(title(tv.name, 20f))
            card.addView(subtitle("${tv.ip} · ${if (connected) "conectada" else "desconectada"}"))
            val row = row()
            row.addView(button("Abrir controle", primary = true) {
                screen = Screen.REMOTE
                targetName = tv.name
                targetUuid = tv.uuid
                render()
                if (!connected) connectTo(tv.ip, tv.clientKey, tv.certSha256)
            }, weightParams())
            row.addView(button(if (connected) "Desligar" else "Ligar") {
                powerToggle()
            }, weightParams())
            card.addView(row)
            column.addView(card)
        }

        column.addView(sectionTitle("TVs na rede"))
        column.addView(
            button(if (searching) "Buscando" else "Buscar TVs", primary = true) {
                searchTvs()
            }
        )
        for (i in 0 until discovered.length()) {
            val tv = discovered.optJSONObject(i) ?: continue
            val name = tv.optString("name", "LG TV")
            val ip = tv.optString("ip")
            val card = card()
            card.addView(title(name, 18f))
            card.addView(subtitle(ip))
            card.addView(button("Parear", primary = true) {
                targetName = name
                targetUuid = strOrNull(tv, "uuid")
                val same = saved?.takeIf { it.ip == ip }
                connectTo(ip, same?.clientKey, same?.certSha256)
            })
            column.addView(card)
        }
        if (!searching && discovered.length() == 0) {
            column.addView(subtitle("Nenhuma TV encontrada ainda. Confira se ela está ligada e na mesma rede."))
        }

        column.addView(sectionTitle("Adicionar pelo IP"))
        val ipField = editText("Exemplo: 192.168.0.10", ipText, singleLine = true)
        ipField.inputType = InputType.TYPE_CLASS_PHONE
        ipField.addTextChangedListener(simpleWatcher { ipText = it })
        column.addView(ipField)
        column.addView(button("Parear pelo IP") {
            val ip = ipText.trim()
            if (ip.isEmpty()) {
                toast("Digite o IP da TV")
            } else {
                targetName = "LG TV"
                targetUuid = null
                val same = saved?.takeIf { it.ip == ip }
                connectTo(ip, same?.clientKey, same?.certSha256)
            }
        })

        column.addView(spacer(24))
        column.addView(subtitle("Versão ${BuildConfig.VERSION_NAME} · só rede local, sem conta e sem anúncio"))
        column.addView(button("Verificar atualização") { checkUpdateManual() })
        return scroll(column)
    }

    private fun remoteView(): View {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(BG)
        }
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(16), dp(14), dp(16), dp(8))
        }
        val names = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }
        names.addView(title(saved?.name ?: targetName, 20f))
        statusLabel = statusText()
        names.addView(statusLabel)
        header.addView(names, LinearLayout.LayoutParams(0, wrap(), 1f))
        header.addView(button("Trocar TV") {
            screen = Screen.HUB
            render()
            searchTvs()
        })
        header.addView(button(if (connected) "Desligar" else "Ligar", primary = true) {
            powerToggle()
        })
        root.addView(header)

        val content = when (tab) {
            Tab.CONTROL -> controlTab()
            Tab.APPS -> appsTab()
            Tab.KEYBOARD -> keyboardTab()
        }
        root.addView(
            content,
            LinearLayout.LayoutParams(match(), 0, 1f)
        )

        val tabs = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(SURFACE)
            setPadding(dp(8), dp(8), dp(8), dp(10))
        }
        tabs.addView(tabButton("Controle", Tab.CONTROL), weightParams())
        tabs.addView(tabButton("Apps e HDMI", Tab.APPS), weightParams())
        tabs.addView(tabButton("Teclado", Tab.KEYBOARD), weightParams())
        root.addView(tabs)
        return root
    }

    private fun controlTab(): View {
        val column = column()
        val top = row()
        top.addView(button("Home") { sendButton("HOME") }, weightParams())
        top.addView(button("Voltar") { sendButton("BACK") }, weightParams())
        top.addView(button("Menu") { sendButton("MENU") }, weightParams())
        column.addView(top)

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
        column.addView(dpad)

        val volumeRow = row()
        volumeRow.addView(bigButton("−") {
            sendButton("VOLUMEDOWN")
            handler.postDelayed({ refreshVolume() }, 400)
        }, weightParams())
        volumeLabel = title(volume?.toString() ?: "-", 28f).apply {
            gravity = Gravity.CENTER
        }
        volumeRow.addView(volumeLabel, weightParams())
        volumeRow.addView(bigButton("+") {
            sendButton("VOLUMEUP")
            handler.postDelayed({ refreshVolume() }, 400)
        }, weightParams())
        column.addView(volumeRow)

        val second = row()
        second.addView(button(if (muted) "Som ligado" else "Mudo") {
            sendButton("MUTE")
            handler.postDelayed({ refreshVolume() }, 400)
        }, weightParams())
        second.addView(button("Teclado", primary = true) {
            tab = Tab.KEYBOARD
            render()
        }, weightParams())
        column.addView(second)

        column.addView(sectionTitle("Mídia"))
        val media = row()
        media.addView(button("|◀◀") { sendButton("REWIND") }, weightParams())
        media.addView(button("▶") { sendButton("PLAY") }, weightParams())
        media.addView(button("❚❚") { sendButton("PAUSE") }, weightParams())
        media.addView(button("■") { sendButton("STOP") }, weightParams())
        media.addView(button("▶▶|") { sendButton("FASTFORWARD") }, weightParams())
        column.addView(media)
        return scroll(column)
    }

    private fun appsTab(): View {
        val column = column()
        column.addView(sectionTitle("Entradas"))
        val entradas = inputs
        if (entradas == null || entradas.length() == 0) {
            column.addView(subtitle("Carregando entradas"))
        } else {
            val grid = GridLayout(this).apply { columnCount = 3 }
            for (i in 0 until entradas.length()) {
                val input = entradas.optJSONObject(i) ?: continue
                val id = input.optString("id")
                val label = input.optString("label", id)
                val params = GridLayout.LayoutParams(
                    GridLayout.spec(GridLayout.UNDEFINED, 1f),
                    GridLayout.spec(GridLayout.UNDEFINED)
                ).apply {
                    width = 0
                    setMargins(dp(4), dp(4), dp(4), dp(4))
                }
                grid.addView(button(label) {
                    await(controller.withField("switch_input", "id", id), {
                        toast("Entrada $label")
                    })
                }, params)
            }
            column.addView(grid)
        }

        val header = row()
        header.addView(sectionTitle("Apps"), weightParams())
        header.addView(button("Atualizar") { refreshAppsAndInputs() })
        column.addView(header)

        val lista = apps
        if (lista == null || lista.length() == 0) {
            column.addView(subtitle("Carregando apps"))
        } else {
            for (i in 0 until lista.length()) {
                val app = lista.optJSONObject(i) ?: continue
                val id = app.optString("id")
                val title = app.optString("title", id)
                val iconUrl = strOrNull(app, "icon")
                val rowView = LinearLayout(this).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    background = rounded(SURFACE)
                    setPadding(dp(12), dp(10), dp(12), dp(10))
                    isClickable = true
                    isFocusable = true
                    setOnClickListener {
                        await(controller.withField("launch_app", "id", id), {
                            toast("Abrindo $title")
                        })
                    }
                }
                val icon = ImageView(this).apply {
                    layoutParams = LinearLayout.LayoutParams(dp(44), dp(44))
                    scaleType = ImageView.ScaleType.CENTER_CROP
                    background = rounded(SURFACE_ALT)
                    tag = iconUrl
                }
                loadIcon(icon, iconUrl)
                rowView.addView(icon)
                rowView.addView(
                    title(title, 17f).apply {
                        setPadding(dp(14), 0, 0, 0)
                    },
                    LinearLayout.LayoutParams(0, wrap(), 1f)
                )
                val params = LinearLayout.LayoutParams(match(), wrap())
                params.setMargins(0, dp(4), 0, dp(4))
                column.addView(rowView, params)
            }
        }
        return scroll(column)
    }

    private fun keyboardTab(): View {
        val column = column()
        column.addView(sectionTitle("Escrever na TV"))
        column.addView(
            subtitle("Cole ou digite aqui e envie para o campo aberto na TV.")
        )
        val field = editText("Texto para a TV", keyboardText, singleLine = false)
        field.minLines = 6
        field.gravity = Gravity.TOP
        field.addTextChangedListener(simpleWatcher { keyboardText = it })
        column.addView(field)
        column.addView(button("Colar da área de transferência") {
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
        column.addView(button("Enviar para a TV", primary = true) {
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
        column.addView(row)
        column.addView(
            subtitle("O teclado da TV pode se comportar diferente em cada app. Se um campo não aceitar, tente enviar de novo com o campo focado.")
        )
        return scroll(column)
    }

    private fun loadIcon(view: ImageView, url: String?) {
        if (url.isNullOrBlank()) return
        iconCache[url]?.let {
            view.setImageBitmap(it)
            return
        }
        iconExecutor.execute {
            try {
                val c = URL(url).openConnection() as HttpURLConnection
                c.connectTimeout = 5000
                c.readTimeout = 5000
                val bitmap = c.inputStream.use { BitmapFactory.decodeStream(it) }
                c.disconnect()
                if (bitmap != null) {
                    iconCache[url] = bitmap
                    runOnUiThread {
                        if (view.tag == url) view.setImageBitmap(bitmap)
                    }
                }
            } catch (_: Exception) {
            }
        }
    }

    // ---------- peças de interface ----------

    private fun dp(value: Int): Int =
        (value * resources.displayMetrics.density).toInt()

    private fun match() = ViewGroup.LayoutParams.MATCH_PARENT
    private fun wrap() = ViewGroup.LayoutParams.WRAP_CONTENT

    private fun weightParams() =
        LinearLayout.LayoutParams(0, wrap(), 1f).apply {
            setMargins(dp(4), dp(4), dp(4), dp(4))
        }

    private fun column() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setBackgroundColor(BG)
        setPadding(dp(16), dp(16), dp(16), dp(24))
    }

    private fun row() = LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }

    private fun scroll(content: View) = ScrollView(this).apply {
        setBackgroundColor(BG)
        isFillViewport = true
        addView(content)
    }

    private fun card() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        background = rounded(SURFACE)
        setPadding(dp(14), dp(12), dp(14), dp(12))
        layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
            setMargins(0, dp(6), 0, dp(6))
        }
    }

    private fun rounded(color: Int, radius: Int = 14) =
        GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(radius).toFloat()
            setColor(color)
        }

    private fun title(text: String, size: Float = 26f) = TextView(this).apply {
        this.text = text
        textSize = size
        setTextColor(TEXT)
        typeface = Typeface.DEFAULT_BOLD
        setPadding(0, dp(4), 0, dp(4))
    }

    private fun sectionTitle(text: String) = title(text, 18f).apply {
        setPadding(0, dp(18), 0, dp(6))
    }

    private fun subtitle(text: String) = TextView(this).apply {
        this.text = text
        textSize = 14f
        setTextColor(MUTED)
        setPadding(0, dp(2), 0, dp(8))
    }

    private fun statusText() = TextView(this).apply {
        text = status
        textSize = 14f
        setTextColor(if (connected) GREEN else MUTED)
        setPadding(0, dp(2), 0, dp(8))
    }

    private fun button(
        text: String,
        primary: Boolean = false,
        onClick: () -> Unit,
    ) = Button(this).apply {
        this.text = text
        isAllCaps = false
        textSize = 15f
        setTextColor(Color.WHITE)
        background = rounded(if (primary) BLUE else SURFACE_ALT)
        minHeight = dp(48)
        setPadding(dp(12), dp(8), dp(12), dp(8))
        layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
            setMargins(dp(4), dp(4), dp(4), dp(4))
        }
        setOnClickListener { onClick() }
    }

    private fun bigButton(
        text: String,
        primary: Boolean = false,
        onClick: () -> Unit,
    ) = button(text, primary, onClick).apply {
        textSize = 22f
        typeface = Typeface.DEFAULT_BOLD
        minHeight = dp(64)
    }

    private fun tabButton(text: String, target: Tab): Button {
        val selected = tab == target
        return button(text, primary = selected) {
            tab = target
            render()
            if (target == Tab.APPS && apps == null) refreshAppsAndInputs()
            if (target == Tab.CONTROL) refreshVolume()
        }.apply {
            setTextColor(if (selected) Color.WHITE else MUTED)
            if (!selected) background = rounded(SURFACE)
        }
    }

    private fun editText(hint: String, value: String, singleLine: Boolean) =
        EditText(this).apply {
            this.hint = hint
            setText(value)
            setSelection(value.length)
            setSingleLine(singleLine)
            textSize = 17f
            setTextColor(TEXT)
            setHintTextColor(MUTED)
            background = rounded(SURFACE)
            setPadding(dp(14), dp(12), dp(14), dp(12))
            layoutParams = LinearLayout.LayoutParams(match(), wrap()).apply {
                setMargins(dp(4), dp(6), dp(4), dp(6))
            }
        }

    private fun spacer(height: Int) = View(this).apply {
        layoutParams = LinearLayout.LayoutParams(match(), dp(height))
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
    }

    private fun toast(text: String) {
        Toast.makeText(this, text, Toast.LENGTH_SHORT).show()
    }

    private fun strOrNull(json: JSONObject, key: String): String? {
        if (!json.has(key) || json.isNull(key)) return null
        return json.optString(key).takeIf { it.isNotBlank() && it != "null" }
    }

    companion object {
        private val BG = Color.parseColor("#0B0F14")
        private val SURFACE = Color.parseColor("#151C24")
        private val SURFACE_ALT = Color.parseColor("#1F2933")
        private val BLUE = Color.parseColor("#2F7CF6")
        private val TEXT = Color.parseColor("#F2F5F8")
        private val MUTED = Color.parseColor("#9AA7B4")
        private val GREEN = Color.parseColor("#4ADE80")
    }
}
