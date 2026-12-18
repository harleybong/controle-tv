# A ponte JNI resolve os métodos pelo nome exato da classe e do
# método: Java_app_controletv_RustCore_nativeCreate e irmãos.
# Renomear qualquer um quebra a ligação com o Rust em silêncio.
-keep class app.controletv.RustCore { *; }
-keepclasseswithmembernames class * {
    native <methods>;
}

# Declarado no manifesto para abrir o APK baixado. O R8 já guarda
# componentes do manifesto, a regra deixa a intenção explícita.
-keep class androidx.core.content.FileProvider { *; }
