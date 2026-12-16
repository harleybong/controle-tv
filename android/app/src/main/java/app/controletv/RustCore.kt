package app.controletv

/**
 * Ponte JNI com o núcleo Rust, mesmo padrão do Recomp Save Sync.
 * A sessão vive no Rust e a fronteira é JSON: a conexão SSAP e o
 * soquete de botões continuam abertos entre um toque e outro.
 */
object RustCore {

    val available: Boolean = try {
        System.loadLibrary("controletv")
        true
    } catch (_: Throwable) {
        false
    }

    @JvmStatic
    external fun nativeCreate(): Long

    @JvmStatic
    external fun nativeDestroy(id: Long)

    @JvmStatic
    external fun nativeCommand(id: Long, json: String): String?

    @JvmStatic
    external fun nativeVersion(): String?
}
