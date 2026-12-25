package com.winlator.plume;

import android.app.ActivityManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;

import androidx.preference.PreferenceManager;

import com.winlator.MainActivity;
import com.winlator.XServerDisplayActivity;
import com.winlator.container.Container;
import com.winlator.container.ContainerManager;
import com.winlator.container.GraphicsDrivers;
import com.winlator.xenvironment.RootFS;
import com.winlator.xenvironment.RootFSInstaller;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.util.List;

/**
 * Plume's entry point into Winlator: get the runtime ready (pack, system files, one container)
 * without any of Winlator's screens, then start a game in it. Called from Plume's Kotlin plugin.
 */
public final class PlumeRuntime {
    /** The container Plume runs its games in. */
    private static final String CONTAINER_KEY = "plume_container_id";
    public static final String GAME_PROCESS_SUFFIX = ":game";

    public interface Progress {
        /**
         * {@code stage}: "download", "verify", "unpack" (the pack), "system" (unpacking Wine and
         * its system files), "container" (creating the Windows environment).
         */
        void update(String stage, long done, long total);
    }

    private PlumeRuntime() {}

    /** Why this device cannot use the built-in runtime, or {@code null} when it can. */
    public static String unsupportedReason(Context context) {
        if (!PathPatcher.PLUME_PACKAGE.equals(context.getPackageName())) {
            return "The built-in Windows runtime only works in the app with id " + PathPatcher.PLUME_PACKAGE + ".";
        }
        boolean arm64 = false;
        for (String abi : Build.SUPPORTED_64_BIT_ABIS) arm64 |= abi.equals("arm64-v8a");
        if (!arm64) return "The built-in Windows runtime needs a 64-bit ARM device.";
        return null;
    }

    private static boolean systemReady(Context context) {
        RootFS rootFS = RootFS.find(context);
        return rootFS.isValid() && rootFS.getVersion() >= RootFSInstaller.LATEST_VERSION;
    }

    /**
     * The OpenGL driver Plume runs games with: Mesa's Zink (OpenGL on the Vulkan driver). Winlator's
     * default, Gladio, translates OpenGL to OpenGL ES and lacks calls that Godot 3 and other
     * desktop-OpenGL games need (they showed grey or black screens); with Zink they run. Direct3D
     * games go through DXVK on Vulkan and never load it.
     */
    private static final String OPENGL_DRIVER = GraphicsDrivers.ZINK;
    /** Which OpenGL default this install has applied, so each change happens once. */
    private static final String OPENGL_DEFAULT_KEY = "plume_opengl_default";

    private static String defaultGraphicsDriver(Context context) {
        String[] drivers = GraphicsDrivers.parseIdentifiers(GraphicsDrivers.getDefaultDriver(context));
        return usableVulkanDriver(drivers[0])+","+OPENGL_DRIVER;
    }

    /**
     * Whether Winlator's bundled Turnip can work here. It shares the game's frames through a dma-buf
     * heap or ion; with neither (the Steam Frame's Android container, whose Adreno is reached through
     * Mesa's own Turnip) it cannot map GPU memory, and every game fails to draw. Vortek, which wraps
     * the system's Vulkan driver, works there.
     */
    private static boolean turnipCanShareBuffers() {
        return new File("/dev/dma_heap/system").exists() || new File("/dev/ion").exists();
    }

    private static String usableVulkanDriver(String driver) {
        return GraphicsDrivers.TURNIP.equals(driver) && !turnipCanShareBuffers() ? GraphicsDrivers.VORTEK : driver;
    }

    /** Move a container off Turnip where Turnip cannot work (see {@link #turnipCanShareBuffers}). */
    private static void applyVulkanFallback(Container container) {
        String[] drivers = GraphicsDrivers.parseIdentifiers(container.getGraphicsDriver());
        String usable = usableVulkanDriver(drivers[0]);
        if (!usable.equals(drivers[0])) {
            container.setGraphicsDriver(usable+","+drivers[1]);
            container.saveData();
        }
    }

    /**
     * Move a container still on Winlator's default OpenGL driver to Plume's, once. A driver chosen
     * in Winlator's settings (before or after) is left alone.
     */
    private static void applyOpenGLDefault(Context context, Container container) {
        SharedPreferences prefs = prefs(context);
        if (OPENGL_DRIVER.equals(prefs.getString(OPENGL_DEFAULT_KEY, null))) return;
        String[] drivers = GraphicsDrivers.parseIdentifiers(container.getGraphicsDriver());
        if (GraphicsDrivers.GLADIO.equals(drivers[1])) {
            container.setGraphicsDriver(drivers[0]+","+OPENGL_DRIVER);
            container.saveData();
        }
        prefs.edit().putString(OPENGL_DEFAULT_KEY, OPENGL_DRIVER).apply();
    }

    private static Container container(Context context, ContainerManager manager) {
        int id = prefs(context).getInt(CONTAINER_KEY, 0);
        return id > 0 ? manager.getContainerById(id) : null;
    }

    private static SharedPreferences prefs(Context context) {
        return PreferenceManager.getDefaultSharedPreferences(context);
    }

    /** The Windows user games run as inside the container (its profile is `drive_c/users/<user>`). */
    public static final String WINDOWS_USER = RootFS.USER;

    /**
     * The Wine prefix of Plume's container (the folder holding `drive_c`), or null before setup.
     * Plume's own process can read it, so saves outside a game's folder can be synced.
     */
    public static File windowsPrefix(Context context) {
        Container container = container(context, new ContainerManager(context));
        return container == null ? null : new File(container.getRootDir(), ".wine");
    }

    public static boolean isReady(Context context) {
        if (unsupportedReason(context) != null) return false;
        if (!RuntimePack.isInstalled(context) || !systemReady(context)) return false;
        return container(context, new ContainerManager(context)) != null;
    }

    /** Download and set up whatever is missing. Blocking: call it off the main thread. */
    public static synchronized void prepare(Context context, Progress progress) throws IOException {
        String unsupported = unsupportedReason(context);
        if (unsupported != null) throw new IOException(unsupported);

        RuntimePack.install(context, progress::update);

        if (!systemReady(context)) {
            progress.update("system", 0, 0);
            if (!RootFSInstaller.installSync(context, (done, total) -> progress.update("system", done, total))) {
                throw new IOException("Unpacking Wine and its system files failed. Is there enough free storage (about 1 GB)?");
            }
        }

        ContainerManager manager = new ContainerManager(context);
        if (container(context, manager) == null) {
            progress.update("container", 0, 0);
            try {
                JSONObject data = new JSONObject();
                data.put("name", "Plume");
                data.put("graphicsDriver", defaultGraphicsDriver(context));
                Container created = manager.createContainer(data);
                if (created == null) throw new IOException("Creating the Windows environment failed. Is there enough free storage?");
                prefs(context).edit().putInt(CONTAINER_KEY, created.id).putString(OPENGL_DEFAULT_KEY, OPENGL_DRIVER).commit();
            }
            catch (JSONException e) {
                throw new IOException(e);
            }
        }
    }

    /**
     * The intent that runs {@code exePath} (an absolute path below the Download folder, which
     * Winlator maps to D:) with {@code args} appended to its command line as they are.
     */
    public static Intent launchIntent(Context context, String exePath, String args, String gameId, String box64Preset, boolean unity6PointerFix) throws IOException {
        Container container = container(context, new ContainerManager(context));
        if (container == null) throw new IOException("The built-in Windows runtime is not set up yet.");
        if (isRunning(context)) throw new IOException("A Windows game or the runtime settings are still open. Close them, then press Play again.");
        applyOpenGLDefault(context, container);
        applyVulkanFallback(container);
        Intent intent = new Intent(context, XServerDisplayActivity.class);
        intent.putExtra("container_id", container.id);
        intent.putExtra("exec_path", exePath);
        if (args != null && !args.isEmpty()) intent.putExtra("plume_exec_args", args);
        intent.putExtra("plume_game_id", gameId);
        if (box64Preset != null && !box64Preset.isEmpty()) intent.putExtra("plume_box64_preset", box64Preset);
        if (unity6PointerFix) intent.putExtra("plume_unity6_ptrfix", true);
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return intent;
    }

    /** Winlator's own screens: container settings, drivers, input controls. */
    public static Intent settingsIntent(Context context) {
        Intent intent = new Intent(context, MainActivity.class);
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return intent;
    }

    private static ActivityManager.RunningAppProcessInfo gameProcess(Context context) {
        ActivityManager am = (ActivityManager)context.getSystemService(Context.ACTIVITY_SERVICE);
        List<ActivityManager.RunningAppProcessInfo> processes = am.getRunningAppProcesses();
        if (processes == null) return null;
        String name = context.getPackageName() + GAME_PROCESS_SUFFIX;
        for (ActivityManager.RunningAppProcessInfo p : processes) {
            if (name.equals(p.processName)) return p;
        }
        return null;
    }

    /**
     * Is a game (or Winlator's screens) open? A game in the background still counts: its
     * foreground service keeps it important. A process Android merely keeps cached does not.
     */
    public static boolean isRunning(Context context) {
        ActivityManager.RunningAppProcessInfo p = gameProcess(context);
        return p != null && p.importance < ActivityManager.RunningAppProcessInfo.IMPORTANCE_SERVICE;
    }

    /**
     * End a game process that is still around but idle, so the next game starts afresh.
     * Returns whether one was ended.
     */
    public static boolean stopIdleGameProcess(Context context) {
        ActivityManager.RunningAppProcessInfo p = gameProcess(context);
        if (p != null && p.importance >= ActivityManager.RunningAppProcessInfo.IMPORTANCE_SERVICE) {
            android.os.Process.killProcess(p.pid);
            return true;
        }
        return false;
    }
}
