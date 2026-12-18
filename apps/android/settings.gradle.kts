pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        if (providers.environmentVariable("GITHUB_ACTIONS").orNull == "true") {
            // Maven Central can rate-limit these large test-only runtime JARs.
            maven("https://maven-central.storage-download.googleapis.com/maven2/") {
                content { includeModule("org.robolectric", "android-all-instrumented") }
            }
        }
        google()
        mavenCentral()
    }
}

rootProject.name = "UniSyncAndroid"
include(":app")
