# Winlator inside Plume. Its native code calls back into Java by name, and parts of it are
# looked up by reflection, so none of it may be renamed or removed.
-keep class com.winlator.** { *; }
-keep class com.github.luben.zstd.** { *; }
-keep class org.apache.commons.compress.** { *; }
-keep class org.tukaani.xz.** { *; }
-dontwarn com.github.luben.zstd.**
-dontwarn org.apache.commons.compress.**
-dontwarn org.tukaani.xz.**
-dontwarn org.brotli.dec.**
-dontwarn org.objectweb.asm.**
-dontwarn com.github.luben.zstd.util.**
