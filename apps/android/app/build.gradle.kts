plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "org.unisync.android"
    compileSdk = 35

    defaultConfig {
        applicationId = "org.unisync.android"
        minSdk = 26
        targetSdk = 35
        versionCode = 3
        versionName = "0.3.0"

        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    val releaseKeystore = System.getenv("UNISYNC_ANDROID_KEYSTORE")
    signingConfigs {
        if (!releaseKeystore.isNullOrBlank()) {
            create("unisyncRelease") {
                storeFile = file(releaseKeystore)
                storePassword = checkNotNull(System.getenv("UNISYNC_ANDROID_STORE_PASSWORD"))
                keyAlias = checkNotNull(System.getenv("UNISYNC_ANDROID_KEY_ALIAS"))
                keyPassword = checkNotNull(System.getenv("UNISYNC_ANDROID_KEY_PASSWORD"))
            }
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.findByName("unisyncRelease")
            isMinifyEnabled = false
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

    buildFeatures {
        compose = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")

    // Pure-Java QR encoder for the Circle "Add device" QR card (no camera / no Play Services)
    implementation("com.google.zxing:core:3.5.3")

    // Opt-in Shizuku API for silent background Android-to-Desktop clipboard capture
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")
}
