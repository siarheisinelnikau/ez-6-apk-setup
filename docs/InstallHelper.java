import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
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
 *   committed=<id>     the requested version is installed
 *   failed=<text>      staging failed, or Android closed the session without it
 *   unconfirmed=<text> the requested version was not seen before the wait ended
 *
 * The outcome is read back from the package manager. The helper registers no
 * session callback and receives no broadcast; commit() is handed an IntentSender
 * only because it refuses to commit without one.
 */
public class InstallHelper {
    /** The commit is asynchronous; how long to wait for the package before
     *  the size of the APK is counted. */
    private static final long INSTALL_TIMEOUT_MS = 60_000L;
    /** A larger package takes longer to optimize: one more second per MiB.
     *  The Windows app allows two per MiB for the copy and this wait. */
    private static final long INSTALL_MS_PER_MIB = 1_000L;
    private static final long POLL_INTERVAL_MS = 500L;
    /** Android does not close the session and publish the package in one
     *  step, so the requested version is still waited for this long after the
     *  session has been closed. */
    private static final long SESSION_CLOSED_GRACE_MS = 5_000L;

    public static void main(String[] args) {
        try {
            run(args);
        } catch (Throwable t) {
            // The Windows app reads the outcome from these lines, so a crash
            // has to report a failure the same way the installer does.
            System.out.println("failed=" + t);
            report(t);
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
            // A reason that goes nowhere is a reason nobody reads, and the
            // session can still be created without this setter, so the failure
            // is reported and the installation goes on.
            System.out.println("note=setInstallerPackageName failed: " + describe(e));
            report(e);
        }
        int sessionId = installer.createSession(params);
        System.out.println("session=" + sessionId);
        System.out.flush();

        boolean submitted = false;
        try {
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

                // commit() insists on an IntentSender to report to and has no
                // overload without one, so it is handed a broadcast nobody
                // listens for. The answer is read back from the package
                // manager below; apart from the session this process created,
                // the helper leaves nothing registered in the system.
                PendingIntent pending = PendingIntent.getBroadcast(
                        shellCtx,
                        sessionId,
                        new Intent("com.installhelper.INSTALL_COMPLETE"),
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
                session.commit(pending.getIntentSender());
                submitted = true;
            }

            // The commit is asynchronous, so the requested version is waited
            // for rather than assumed. Android closes the session once it has
            // finished with it, and a session it closed without leaving the
            // requested version behind was refused: waiting longer will not
            // change that answer.
            long deadline = SystemClock.elapsedRealtime() + INSTALL_TIMEOUT_MS
                    + new File(apkPath).length() / (1024 * 1024) * INSTALL_MS_PER_MIB;
            long installed;
            long closedAt = 0;
            for (;;) {
                installed = versionCode(pm, name);
                if (installed == versionCode) {
                    System.out.println("committed=" + sessionId);
                    return;
                }
                long now = SystemClock.elapsedRealtime();
                if (installer.getSessionInfo(sessionId) == null) {
                    if (closedAt != 0 && now - closedAt >= SESSION_CLOSED_GRACE_MS) {
                        System.out.println("failed=Android closed session " + sessionId
                                + " without " + name + " version " + versionCode + " ("
                                + (installed < 0 ? "package absent" : "observed version " + installed) + ")");
                        return;
                    }
                    if (closedAt == 0) {
                        closedAt = now;
                    }
                } else {
                    closedAt = 0;
                }
                long remaining = deadline - now;
                if (remaining <= 0) {
                    break;
                }
                Thread.sleep(Math.min(POLL_INTERVAL_MS, remaining));
            }
            System.out.println("unconfirmed=session " + sessionId + " for " + name
                    + " version " + versionCode + " ("
                    + (installed < 0 ? "package absent at last check" : "observed version " + installed)
                    + ")");
        } catch (Throwable e) {
            if (!submitted) {
                throw e;
            }
            System.out.println("unconfirmed=session " + sessionId + ": " + describe(e));
            report(e);
        } finally {
            try {
                if (!submitted) {
                    installer.abandonSession(sessionId);
                }
            } catch (RuntimeException e) {
                System.out.println("note=abandoning the session failed: " + describe(e));
            } finally {
                System.out.flush();
            }
        }
    }

    /** A throwable and its causes, as one line of text for the log. */
    private static String describe(Throwable t) {
        StringBuilder text = new StringBuilder(String.valueOf(t));
        for (Throwable cause = t.getCause(); cause != null && cause != t; cause = cause.getCause()) {
            text.append(" <- ").append(cause);
        }
        StackTraceElement[] trace = t.getStackTrace();
        if (trace.length > 0) {
            text.append(" at ").append(trace[0]);
        }
        return text.toString();
    }

    /** The caught throwable with its stack, on stdout where the log can see it. */
    private static void report(Throwable t) {
        for (StackTraceElement frame : t.getStackTrace()) {
            System.out.println("note=" + frame);
        }
        for (Throwable cause = t.getCause(); cause != null && cause != t; cause = cause.getCause()) {
            for (StackTraceElement frame : cause.getStackTrace()) {
                System.out.println("note=" + frame);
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

}
