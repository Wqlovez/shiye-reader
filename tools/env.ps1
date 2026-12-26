# Dot-source this file in a PowerShell session before building:
#   . .\tools\env.ps1
# All tools live outside the repository so the workspace stays source-only.
$env:CARGO_HOME = (Join-Path $PSScriptRoot '..\.cache\cargo-home')
$env:RUSTUP_HOME = 'D:\dev\reader-tools\rustup'
$env:JAVA_HOME = 'D:\dev\jdk17\jdk-17.0.20.1+1'
$env:ANDROID_HOME = 'D:\dev\android-sdk'
$env:ANDROID_SDK_ROOT = 'D:\dev\android-sdk'
$env:NDK_HOME = 'D:\dev\android-sdk\ndk\28.2.13676358'
$env:TAURI_CLI = 'D:\dev\reader-tools\npm\node_modules\@tauri-apps\cli\tauri.js'
$env:PATH = "D:\dev\reader-tools\bin;D:\dev\reader-tools\cargo\bin;$env:JAVA_HOME\bin;$env:ANDROID_HOME\platform-tools;$env:PATH"
if (-not $env:READER_NO_PROXY) {
    $env:HTTPS_PROXY = 'http://127.0.0.1:7890'
    $env:HTTP_PROXY = 'http://127.0.0.1:7890'
    $env:NODE_USE_ENV_PROXY = '1'
}
# Make Gradle downloads use the same local proxy (used only when building here).
$env:GRADLE_OPTS = '-Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=7890 -Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=7890'
$env:JAVA_TOOL_OPTIONS = '-Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=7890 -Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=7890'
