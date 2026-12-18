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
        versionCode = 17
        versionName = "0.10.0"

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
            isMinifyEnabled = true
            isShrinkResources = true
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

    testOptions {
        unitTests.isIncludeAndroidResources = true
    }

    buildFeatures {
        aidl = true
        compose = true
        buildConfig = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
            excludes += listOf("**/libiroh.so", "**/libiroh_relay.so")
        }
    }
}

dependencies {
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")

    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    // Pinned to latest versions compatible with compileSdk 35 & AGP 8.7.3 (newer releases require SDK 36 / AGP 8.9+).
    //noinspection GradleDependency
    implementation("androidx.core:core-ktx:1.15.0")
    //noinspection GradleDependency
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    //noinspection GradleDependency
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    //noinspection GradleDependency
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material3:material3-window-size-class")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")

    // FOSS CameraX + Pure-Java ZXing for QR scanning and encoding (zero Play Services)
    val cameraXVersion = "1.4.2"
    //noinspection GradleDependency
    implementation("androidx.camera:camera-core:$cameraXVersion")
    //noinspection GradleDependency
    implementation("androidx.camera:camera-camera2:$cameraXVersion")
    //noinspection GradleDependency
    implementation("androidx.camera:camera-lifecycle:$cameraXVersion")
    //noinspection GradleDependency
    implementation("androidx.camera:camera-view:$cameraXVersion")
    implementation("com.google.zxing:core:3.5.3")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.14.1")
}
