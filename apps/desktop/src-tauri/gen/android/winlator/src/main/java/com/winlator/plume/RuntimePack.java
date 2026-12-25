package com.winlator.plume;

import android.content.Context;

import com.winlator.core.FileUtils;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Enumeration;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/**
 * Winlator's large archives (Wine and its system files, Box64, graphics drivers, DXVK, Windows
 * components; about 150 MB) are not part of Plume's APK. The first time a Windows game is
 * played they are taken from the official Winlator release of the same version, checked
 * against a pinned SHA-256, and kept in {@code files/winlator-pack/}. Everything else
 * (configuration, input profiles, icons) is in the APK as usual.
 */
public final class RuntimePack {
    public static final String VERSION = "11.3";
    public static final String URL = "https://github.com/brunodev85/winlator/releases/download/v11.3.0/Winlator_11.3.apk";
    public static final String SHA256 = "5593adf02d807874fed7a734bdc90b9bbbdd85aae1f4403c38369f17799630dc";
    public static final long SIZE = 157728899L;

    private static final String MARKER = ".installed";

    public interface Progress {
        /** {@code stage} is "download", "verify" or "unpack"; {@code total} is 0 when unknown. */
        void update(String stage, long done, long total);
    }

    private RuntimePack() {}

    public static File dir(Context context) {
        return new File(context.getFilesDir(), "winlator-pack");
    }

    private static File download(Context context) {
        return new File(context.getFilesDir(), "winlator-" + VERSION + ".apk.part");
    }

    public static boolean isInstalled(Context context) {
        File marker = new File(dir(context), MARKER);
        if (!marker.isFile()) return false;
        try {
            return FileUtils.readString(marker).trim().equals(VERSION);
        }
        catch (Exception e) {
            return false;
        }
    }

    /** An archive or other asset: from the pack when it is there, otherwise from the APK. */
    public static InputStream open(Context context, String assetFile) throws IOException {
        File file = new File(dir(context), assetFile);
        if (file.isFile()) return new BufferedInputStream(new FileInputStream(file), 64 * 1024);
        return context.getAssets().open(assetFile);
    }

    /** Download, check and unpack the pack. Blocking; resumes an interrupted download. */
    public static void install(Context context, Progress progress) throws IOException {
        if (isInstalled(context)) return;
        File apk = download(context);
        fetch(apk, progress);

        progress.update("verify", 0, SIZE);
        String actual = sha256(apk);
        if (!actual.equalsIgnoreCase(SHA256)) {
            apk.delete();
            throw new IOException("The downloaded Winlator " + VERSION + " package is damaged (checksum mismatch). Try again.");
        }

        File dir = dir(context);
        FileUtils.delete(dir);
        if (!dir.mkdirs()) throw new IOException("Cannot create " + dir);
        unpack(apk, dir, progress);
        FileUtils.writeString(new File(dir, MARKER), VERSION);
        apk.delete();
    }

    private static void fetch(File target, Progress progress) throws IOException {
        long have = target.isFile() ? target.length() : 0;
        if (have > SIZE) {
            target.delete();
            have = 0;
        }
        if (have == SIZE) return;

        String location = URL;
        for (int redirects = 0; ; redirects++) {
            HttpURLConnection conn = (HttpURLConnection)new URL(location).openConnection();
            conn.setConnectTimeout(30_000);
            conn.setReadTimeout(60_000);
            conn.setInstanceFollowRedirects(false);
            conn.setRequestProperty("User-Agent", "Plume");
            if (have > 0) conn.setRequestProperty("Range", "bytes=" + have + "-");
            int code = conn.getResponseCode();
            if (code >= 300 && code < 400 && redirects < 10) {
                String next = conn.getHeaderField("Location");
                conn.disconnect();
                if (next == null) throw new IOException("Download redirected without a location");
                location = new URL(new URL(location), next).toString();
                continue;
            }
            boolean append = have > 0 && code == HttpURLConnection.HTTP_PARTIAL;
            if (code != HttpURLConnection.HTTP_OK && !append) {
                conn.disconnect();
                throw new IOException("Downloading Winlator " + VERSION + " failed: HTTP " + code);
            }
            if (!append) have = 0;
            try (InputStream in = new BufferedInputStream(conn.getInputStream(), 64 * 1024);
                 OutputStream out = new BufferedOutputStream(new FileOutputStream(target, append), 64 * 1024)) {
                byte[] buffer = new byte[64 * 1024];
                long lastReport = 0;
                int n;
                while ((n = in.read(buffer)) != -1) {
                    out.write(buffer, 0, n);
                    have += n;
                    if (have - lastReport >= 512 * 1024) {
                        progress.update("download", have, SIZE);
                        lastReport = have;
                    }
                }
            }
            finally {
                conn.disconnect();
            }
            progress.update("download", have, SIZE);
            if (have != SIZE) throw new IOException("Downloading Winlator " + VERSION + " stopped early; try again to resume");
            return;
        }
    }

    private static String sha256(File file) throws IOException {
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        }
        catch (NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
        try (InputStream in = new BufferedInputStream(new FileInputStream(file), 64 * 1024)) {
            byte[] buffer = new byte[64 * 1024];
            int n;
            while ((n = in.read(buffer)) != -1) digest.update(buffer, 0, n);
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : digest.digest()) hex.append(String.format("%02x", b));
        return hex.toString();
    }

    /** Copy the APK's {@code assets/**.tzst} into {@code dir}, keeping their paths. */
    private static void unpack(File apk, File dir, Progress progress) throws IOException {
        try (ZipFile zip = new ZipFile(apk)) {
            long total = 0;
            for (Enumeration<? extends ZipEntry> e = zip.entries(); e.hasMoreElements(); ) {
                ZipEntry entry = e.nextElement();
                if (wanted(entry)) total += Math.max(entry.getSize(), 0);
            }
            long done = 0;
            String root = dir.getCanonicalPath() + File.separator;
            for (Enumeration<? extends ZipEntry> e = zip.entries(); e.hasMoreElements(); ) {
                ZipEntry entry = e.nextElement();
                if (!wanted(entry)) continue;
                File out = new File(dir, entry.getName().substring("assets/".length()));
                if (!out.getCanonicalPath().startsWith(root)) continue;
                File parent = out.getParentFile();
                if (parent != null) parent.mkdirs();
                try (InputStream in = zip.getInputStream(entry);
                     OutputStream os = new BufferedOutputStream(new FileOutputStream(out), 64 * 1024)) {
                    byte[] buffer = new byte[64 * 1024];
                    int n;
                    while ((n = in.read(buffer)) != -1) {
                        os.write(buffer, 0, n);
                        done += n;
                    }
                }
                progress.update("unpack", done, total);
            }
        }
    }

    private static boolean wanted(ZipEntry entry) {
        String name = entry.getName();
        return !entry.isDirectory() && name.startsWith("assets/") && name.endsWith(".tzst") && !name.contains("..");
    }
}
