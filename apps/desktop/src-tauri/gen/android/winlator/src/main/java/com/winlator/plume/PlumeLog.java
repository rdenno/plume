package com.winlator.plume;

import android.content.Context;
import android.os.Build;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

/**
 * The record of the last game Plume started: what was run, everything Wine and Box64 printed,
 * how it ended, and any crash of the game process. Plume reads it back (and sends it to the
 * server) when a game would not run. Kept in app storage, overwritten by the next game.
 */
public final class PlumeLog {
    private static final long MAX_BYTES = 3L * 1024 * 1024;
    private static FileOutputStream out;
    private static long written;

    private PlumeLog() {}

    public static File file(Context context) {
        return new File(context.getFilesDir(), "plume-game.log");
    }

    /** Start a new log for a game, and record crashes of this process in it. */
    public static synchronized void start(Context context, String what) {
        close();
        try {
            out = new FileOutputStream(file(context), false);
            written = 0;
        }
        catch (IOException e) {
            out = null;
        }
        line("Plume game log: " + what);
        line("Device: " + Build.MANUFACTURER + " " + Build.MODEL + ", Android " + Build.VERSION.RELEASE
            + " (API " + Build.VERSION.SDK_INT + "), " + String.join(",", Build.SUPPORTED_ABIS));
        line("Runtime pack: " + RuntimePack.VERSION + (RuntimePack.isInstalled(context) ? "" : " (missing)"));

        final Thread.UncaughtExceptionHandler previous = Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler((thread, error) -> {
            StringWriter trace = new StringWriter();
            error.printStackTrace(new PrintWriter(trace));
            line("CRASH in thread " + thread.getName() + ":\n" + trace);
            close();
            if (previous != null) previous.uncaughtException(thread, error);
        });
    }

    public static synchronized void line(String text) {
        if (out == null || written > MAX_BYTES) return;
        String stamp = new SimpleDateFormat("HH:mm:ss.SSS", Locale.ROOT).format(new Date());
        byte[] bytes = (stamp + " " + text + "\n").getBytes(StandardCharsets.UTF_8);
        try {
            out.write(bytes);
            out.flush();
            written += bytes.length;
            if (written > MAX_BYTES) out.write("… (log truncated)\n".getBytes(StandardCharsets.UTF_8));
        }
        catch (IOException e) {
            // Logging must never take the game down.
        }
    }

    public static synchronized void close() {
        if (out == null) return;
        try {
            out.close();
        }
        catch (IOException e) {
            // ignore
        }
        out = null;
    }
}
