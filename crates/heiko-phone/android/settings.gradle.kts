// The Nix package and Gradle debug script supply the native libraries
// and client assets. The Nix package resolves Gradle inputs from deps.json.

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
        google()
        mavenCentral()
    }
}

rootProject.name = "heiko"
include(":app")
