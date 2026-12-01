import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;

import java.io.File;
import java.io.FileInputStream;
import java.io.OutputStream;

/**
 * Installs one APK through PackageInstaller from the adb shell, the way the
 * head unit firmware allows it, then waits until the package manager reports
 * the requested version. Rebuild the bundled dex with
 * scripts/build-helper.ps1.
 *
 * Run on the head unit:
 *   adb shell 'CLASSPATH=/data/local/tmp/InstallHelper.dex
 *       app_process /system/bin InstallHelper /data/local/tmp/app.apk <package> <versionCode>'
 *
 * The Windows app reads the session and terminal verdict from stdout.
 *   session=<id>       a PackageInstaller session was created
 *   committed=<id>     this session succeeded and its version was verified
 *   failed=<text>      staging failed or Android reported a failed session
 *   unconfirmed=<text> Android did not confirm the requested installation
 */
public class InstallHelper {
    /** The commit is asynchronous; how long to wait for the package before
     *  the size of the APK is counted. */
    private static final long INSTALL_TIMEOUT_MS = 60_000L;
    /** A larger package takes longer to optimize: one more second per MiB.
     *  The Windows app allows two per MiB for the copy and this wait. */
    private static final long INSTALL_MS_PER_MIB = 1_000L;
    private static final long POLL_INTERVAL_MS = 500L;

    public static void main(String[] args) {
        try {
            run(args);
        } catch (Throwable t) {
            // The Windows app reads the outcome from these lines, so a crash
            // has to report a failure the same way the installer does.
            System.out.println("failed=" + t);
            t.printStackTrace();
        }
        // ActivityThread.systemMain() can leave non-daemon threads behind,
        // which would keep app_process — and the adb shell the Windows app is
        // waiting on — running after the verdict has been printed.
        System.out.flush();
        System.exit(0);
    }

    static void run(String[] args) throws Throwable {
        if (args.length != 3) {
            throw new IllegalArgumentException("Usage: InstallHelper <apk-path> <package> <versionCode>");
        }
        String apkPath = args[0];
        String name = args[1];
        long versionCode = Long.parseLong(args[2]);

        // The system context needs a Looper of this thread; the message loop
        // itself is not started. The session callback has its own handler.
        Looper.prepare();
        Class<?> atClass = Class.forName("android.app.ActivityThread");
        Object thread = atClass.getMethod("systemMain").invoke(null);
        Context ctx = (Context) atClass.getMethod("getSystemContext").invoke(thread);
        // The PendingIntent is created as com.android.shell (uid 2000) —
        // otherwise AMS forbids the shell from creating it.
        Context shellCtx = ctx.createPackageContext("com.android.shell", 0);

        PackageManager pm = ctx.getPackageManager();
        PackageInfo archive = pm.getPackageArchiveInfo(apkPath, 0);
        if (archive == null || !name.equals(archive.packageName)
                || archive.getLongVersionCode() != versionCode) {
            throw new IllegalArgumentException(
                    "The transferred APK does not match " + name + " version " + versionCode);
        }
        PackageInstaller installer = pm.getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(name);
        // For a NEW package PMS checks the initiator against
        // ro.config.default_app_installer. The system context reports "android",
        // which is refused, so name an allowed installer explicitly. The setter
        // is hidden from the SDK stubs, hence the reflection.
        try {
            params.getClass().getMethod("setInstallerPackageName", String.class)
                    .invoke(params, "com.mega.appstore");
        } catch (Exception e) {
            System.err.println("setInstallerPackageName failed: " + e);
        }
        int sessionId = installer.createSession(params);
        System.out.println("session=" + sessionId);
        System.out.flush();

        HandlerThread callbacks = new HandlerThread("InstallHelper-result");
        callbacks.start();
        SessionResult result = new SessionResult(sessionId);
        boolean submitted = false;
        boolean registered = false;
        try {
            installer.registerSessionCallback(result, new Handler(callbacks.getLooper()));
            registered = true;
            try (PackageInstaller.Session session = installer.openSession(sessionId)) {
                try (FileInputStream in = new FileInputStream(apkPath);
                        OutputStream out = session.openWrite("base.apk", 0, -1)) {
                    byte[] buf = new byte[65536];
                    int n;
                    while ((n = in.read(buf)) != -1) {
                        out.write(buf, 0, n);
                    }
                    out.flush();
                    session.fsync(out);
                }

                // commit needs an IntentSender. SessionCallback supplies the
                // result without registering a broadcast receiver.
                PendingIntent pending = PendingIntent.getBroadcast(
                        shellCtx,
                        sessionId,
                        new Intent("com.installhelper.INSTALL_COMPLETE"),
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
                session.commit(pending.getIntentSender());
                submitted = true;
            }

            // Version polling independently checks the installed state. It
            // cannot prove that this particular session succeeded.
            long deadline = SystemClock.elapsedRealtime() + INSTALL_TIMEOUT_MS
                    + new File(apkPath).length() / (1024 * 1024) * INSTALL_MS_PER_MIB;
            long installed;
            for (;;) {
                if (Boolean.FALSE.equals(result.success)) {
                    System.out.println("failed=Android reported failure for session " + sessionId);
                    return;
                }
                installed = versionCode(pm, name);
                if (Boolean.TRUE.equals(result.success) && installed == versionCode) {
                    System.out.println("committed=" + sessionId);
                    return;
                }
                long remaining = deadline - SystemClock.elapsedRealtime();
                if (remaining <= 0) {
                    break;
                }
                Thread.sleep(Math.min(POLL_INTERVAL_MS, remaining));
            }
            System.out.println("unconfirmed=session " + sessionId + " for " + name
                    + " version " + versionCode + " ("
                    + (installed < 0 ? "package absent at last check" : "observed version " + installed)
                    + ", " + (result.success == null ? "no session result" : "version not verified") + ")");
        } catch (Throwable e) {
            if (!submitted) {
                throw e;
            }
            System.out.println("unconfirmed=session " + sessionId + ": " + e);
            e.printStackTrace();
        } finally {
            try {
                if (!submitted) {
                    installer.abandonSession(sessionId);
                }
            } catch (RuntimeException e) {
                System.err.println("Abandoning session: " + e);
            } finally {
                try {
                    if (registered) {
                        installer.unregisterSessionCallback(result);
                    }
                } catch (RuntimeException e) {
                    System.err.println("Unregistering session callback: " + e);
                } finally {
                    callbacks.quitSafely();
                    System.out.flush();
                }
            }
        }
    }

    /** The installed versionCode of a package, or -1 when it is not installed. */
    @SuppressWarnings("deprecation")
    private static long versionCode(PackageManager pm, String name) {
        try {
            return pm.getPackageInfo(name, 0).getLongVersionCode();
        } catch (PackageManager.NameNotFoundException absent) {
            return -1;
        }
    }

    private static final class SessionResult extends PackageInstaller.SessionCallback {
        private final int expectedSession;
        volatile Boolean success;

        SessionResult(int expectedSession) {
            this.expectedSession = expectedSession;
        }

        @Override public void onCreated(int sessionId) {}
        @Override public void onBadgingChanged(int sessionId) {}
        @Override public void onActiveChanged(int sessionId, boolean active) {}
        @Override public void onProgressChanged(int sessionId, float progress) {}

        @Override public void onFinished(int sessionId, boolean success) {
            if (sessionId == expectedSession) {
                this.success = success;
            }
        }
    }
}
