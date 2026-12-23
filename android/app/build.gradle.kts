plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "app.controletv"
    compileSdk = 34

    defaultConfig {
        applicationId = "app.controletv"
        minSdk = 26
        targetSdk = 34
        versionCode = 10
        versionName = "1.0.0"
        ndk {
            // Primeira versão só arm64, o aparelho de uso. Outros ABIs
            // entram quando houver quem use.
            abiFilters += "arm64-v8a"
        }
    }

    // Assinatura do APK final lida de propriedades do Gradle ou de
    // variáveis de ambiente. No GitHub Actions vêm dos Secrets do
    // repositório. Nenhum keystore ou senha vai para o Git.
    // Sem os dados, o release sai não assinado e o build continua.
    val keystorePath = (findProperty("keystore.path") as String?)
        ?: System.getenv("KEYSTORE_PATH")
    val keystorePassword = (findProperty("keystore.password") as String?)
        ?: System.getenv("KEYSTORE_PASSWORD")
    val keyAliasValue = (findProperty("key.alias") as String?)
        ?: System.getenv("KEY_ALIAS")
    val keyPasswordValue = (findProperty("key.password") as String?)
        ?: System.getenv("KEY_PASSWORD")
    val keystoreFile = keystorePath?.let { file(it) }
    val hasSigning = keystoreFile != null && keystoreFile.exists()
        && !keystorePassword.isNullOrBlank()
        && !keyAliasValue.isNullOrBlank()
        && !keyPasswordValue.isNullOrBlank()
    if (!hasSigning) {
        logger.warn(
            "Assinatura do release ausente: o APK vai sair NÃO ASSINADO. " +
                "Defina KEYSTORE_PATH, KEYSTORE_PASSWORD, KEY_ALIAS e KEY_PASSWORD."
        )
    }

    signingConfigs {
        if (hasSigning) {
            create("release") {
                storeFile = keystoreFile
                storePassword = keystorePassword
                keyAlias = keyAliasValue
                keyPassword = keyPasswordValue
            }
        }
    }

    buildFeatures {
        buildConfig = true
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            if (hasSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}

// Núcleo Rust via cargo-ndk, mesmo padrão do Recomp Save Sync.
// A .so é gerada a cada build e não é commitada. Para validar só a
// interface sem o NDK, use -PskipRustBuild=true, sabendo que esse
// APK não abre o núcleo e não serve para uso.
val skipRustBuild = (findProperty("skipRustBuild") as String?) == "true"
val buildRustArm64 = tasks.register<Exec>("buildRustArm64") {
    workingDir = rootProject.projectDir.parentFile
    commandLine(
        "cargo", "ndk",
        "-t", "arm64-v8a",
        "-o", "android/app/src/main/jniLibs",
        "build", "--release", "-p", "controle-tv-android"
    )
    inputs.dir(file("../../core/src"))
    inputs.dir(file("../../android-jni/src"))
    inputs.file(file("../../Cargo.toml"))
    inputs.file(file("../../core/Cargo.toml"))
    inputs.file(file("../../android-jni/Cargo.toml"))
    outputs.dir(file("src/main/jniLibs/arm64-v8a"))
    onlyIf { !skipRustBuild }
}
tasks.named("preBuild") {
    dependsOn(buildRustArm64)
}

dependencies {
    // Só o FileProvider do androidx.core é usado, sem extensões Kotlin.
    implementation("androidx.core:core:1.13.1")
}
