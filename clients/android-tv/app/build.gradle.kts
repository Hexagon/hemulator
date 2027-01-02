plugins {
    id("com.android.application")
}

dependencies {
    implementation("androidx.webkit:webkit:1.12.1")
}

android {
    namespace = "guru.k56.hemulator"
    compileSdk = 35

    defaultConfig {
        applicationId = "guru.k56.hemulator"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }
}

val webSource = rootProject.file("../../crates/stream/web")

val syncWebAssets = tasks.register<Sync>("syncWebAssets") {
    from(webSource)
    into(layout.projectDirectory.dir("src/main/assets/web"))
}

tasks.named("preBuild") {
    dependsOn(syncWebAssets)
}
