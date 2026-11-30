import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.os.Looper;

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
 * Output contract shared with the Windows app: the last line decides the
 * outcome, the exit code is not looked at.
 *   session=<id>       a PackageInstaller session was created
 *   committed=<id>     the requested version is installed
 *   failed=<text>      the requested version never appeared
 */
public class InstallHelper {
    /** The commit is asynchronous; how long to wait for the package. */
    private static final long INSTALL_TIMEOUT_MS = 60_000L;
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
    }

    static void run(String[] args) throws Exception {
        if (args.length < 3) {
            System.err.println("usage: InstallHelper <apk-path> <package> <versionCode>");
            return;
        }
        String apkPath = args[0];
        String name = args[1];
        long versionCode = Long.parseLong(args[2]);

        // The system context needs a Looper of this thread; the message loop
        // itself is never started, the installer is polled instead.
        Looper.prepare();
        Class<?> atClass = Class.forName("android.app.ActivityThread");
        Object thread = atClass.getMethod("systemMain").invoke(null);
        Context ctx = (Context) atClass.getMethod("getSystemContext").invoke(thread);
        // The PendingIntent is created as com.android.shell (uid 2000) —
        // otherwise AMS forbids the shell from creating it.
        Context shellCtx = ctx.createPackageContext("com.android.shell", 0);

        PackageManager pm = ctx.getPackageManager();
        PackageInstaller installer = pm.getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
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

        PackageInstaller.Session session = installer.openSession(sessionId);
        try {
            OutputStream out = session.openWrite("base.apk", 0, -1);
            FileInputStream in = new FileInputStream(apkPath);
            byte[] buf = new byte[65536];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
            in.close();
            out.flush();
            session.fsync(out);
            out.close();
        } catch (Exception e) {
            session.abandon();
            throw e;
        }

        // commit() insists on an IntentSender. Nobody listens for this one:
        // the outcome is read from the package manager below, so the head unit
        // never has to run anything of ours beyond this short-lived process.
        PendingIntent pending = PendingIntent.getBroadcast(
                shellCtx,
                sessionId,
                new Intent("com.installhelper.INSTALL_COMPLETE"),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        session.commit(pending.getIntentSender());
        session.close();

        // The commit runs on its own; the package manager is the only
        // component that knows when the package is really there.
        long deadline = System.currentTimeMillis() + INSTALL_TIMEOUT_MS;
        long installed = versionCode(pm, name);
        while (installed != versionCode && System.currentTimeMillis() < deadline) {
            Thread.sleep(POLL_INTERVAL_MS);
            installed = versionCode(pm, name);
        }
        if (installed == versionCode) {
            System.out.println("committed=" + sessionId);
            System.out.flush();
            return;
        }
        System.out.println("failed=" + name + " " + versionCode + " is not installed ("
                + (installed < 0 ? "package absent" : "still version " + installed) + ")");
        System.out.flush();
    }

    /** The installed versionCode of a package, or -1 when it is not installed. */
    @SuppressWarnings("deprecation")
    private static long versionCode(PackageManager pm, String name) {
        try {
            return pm.getPackageInfo(name, 0).getLongVersionCode();
        } catch (Exception unknown) {
            return -1;
        }
    }
}
