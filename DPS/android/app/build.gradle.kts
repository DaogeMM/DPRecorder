plugins {
    id("com.android.application")
}

// 版本号跟 DPSimulator 走：仓库根 `Cargo.toml` 的 [workspace.package] version（DPS 与 DPR 共用这一份），
// 不在 APK 工程里另写。versionCode 由三段版本号折算（major*10000 + minor*100 + patch），换版本重新打包即可。
val simulatorVersion = run {
    val section = rootProject.file("../../Cargo.toml").readText().substringAfter("[workspace.package]")
    Regex("""(?m)^\s*version\s*=\s*"([^"]+)"""").find(section)?.groupValues?.get(1)
        ?: error("找不到 [workspace.package] version：../../Cargo.toml")
}
val simulatorVersionNumbers = simulatorVersion.substringBefore('-').split('.').map { it.toInt() }
val simulatorVersionCode = simulatorVersionNumbers.getOrElse(0) { 0 } * 10000 +
    simulatorVersionNumbers.getOrElse(1) { 0 } * 100 +
    simulatorVersionNumbers.getOrElse(2) { 0 }

android {
    namespace = "cn.daoge.dps"
    compileSdk = 35

    defaultConfig {
        applicationId = "cn.daoge.dps"
        minSdk = 26
        targetSdk = 35
        versionCode = simulatorVersionCode
        versionName = simulatorVersion

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    // 运行时的 assets 直接用仓库根那份（DPS 与 DPR 共用），不再往 APK 工程里复制一份。
    // 相对 app/ 往上三层就是 repository/。
    sourceSets["main"].assets.srcDirs("../../../assets")
    // .so 由交叉编译后手工放进 src/main/jniLibs，不进仓库。
    sourceSets["main"].jniLibs.srcDirs("src/main/jniLibs")

    buildTypes {
        getByName("debug") {
            isMinifyEnabled = false
        }
        getByName("release") {
            isMinifyEnabled = false
        }
    }
}
