# ProGuard / R8 rules for Aegisub-Rust (SGMY Fork v3.5.1)
# Preserves all JNI entry points for Rust (`libaegisub_app.so`) and Android GameActivity.

# Keep all Aegisub-Rust activity and platform bridge classes/members for JNI lookup
-keep class org.sgmy.aegisub.** { *; }
-keepclassmembers class org.sgmy.aegisub.** { *; }

# Keep Google Android Game SDK (GameActivity) classes and native JNI hooks
-keep class com.google.androidgamesdk.** { *; }
-keepclassmembers class com.google.androidgamesdk.** { *; }

# Keep AndroidX Games library entry points
-keep class androidx.games.** { *; }
-keepclassmembers class androidx.games.** { *; }

# Keep all native method declarations and their enclosing classes
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}

# Preserve source file, line numbers, generics, and annotations for diagnostics & JNI
-keepattributes SourceFile,LineNumberTable
-keepattributes Signature,InnerClasses,EnclosingMethod,*Annotation*
