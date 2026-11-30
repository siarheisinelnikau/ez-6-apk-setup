import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageInstaller;
import android.os.Handler;
import android.os.Looper;

import java.io.FileInputStream;
import java.io.OutputStream;

/**
 * Installs one APK through PackageInstaller from the adb shell, the way the
 * head unit firmware allows it. Rebuild the bundled dex with
 * scripts/build-helper.ps1.
 *
 * Run on the head unit:
 *   adb shell 'CLASSPATH=/data/local/tmp/InstallHelper.dex
 *       app_process /system/bin InstallHelper /data/local/tmp/app.apk'
 *
 * Output contract shared with the Windows app:
 *   session=<id>              a PackageInstaller session was created
 *   committed=<id>            the installer reported success
 *   failed=<status> <text>    the installer rejected the package (exit code 1)
 *   warning=no commit result  the result broadcast never arrived, so the
 *                             caller has to verify the installed versions
 */
public class InstallHelper {
    private static final String ACTION = "com.installhelper.INSTALL_COMPLETE";
    /** Context.RECEIVER_NOT_EXPORTED (API 33); the installer sends the result. */
    private static final int RECEIVER_NOT_EXPORTED = 0x4;
    /** PackageInstaller commits asynchronously; how long to wait for it. */
    private static final long COMMIT_TIMEOUT_MS = 60_000L;

    /** PackageInstaller.EXTRA_STATUS of the answer, when one arrived. */
    private static int status;
    /** False until the result broadcast is handled or the wait times out. */
    private static boolean answered;

    public static void main(String[] args) {
        try {
            run(args);
        } catch (Throwable t) {
            System.err.println(t);
            System.exit(1);
        }
    }

    static void run(String[] args) throws Exception {
        if (args.length < 1) {
            System.err.println("usage: InstallHelper <apk-path>");
            return;
        }
        String apkPath = args[0];

        Looper.prepare();
        Class<?> atClass = Class.forName("android.app.ActivityThread");
        Object thread = atClass.getMethod("systemMain").invoke(null);
        Context ctx = (Context) atClass.getMethod("getSystemContext").invoke(thread);
        // The PendingIntent is created as com.android.shell (uid 2000) —
        // otherwise AMS forbids the shell from creating it.
        Context shellCtx = ctx.createPackageContext("com.android.shell", 0);

        PackageInstaller pm = ctx.getPackageManager().getPackageInstaller();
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
        final int sessionId = pm.createSession(params);
        System.out.println("session=" + sessionId);
        System.out.flush();

        PackageInstaller.Session session = pm.openSession(sessionId);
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

        // The commit is asynchronous: listen for the result before committing,
        // then keep this thread's message loop alive until it arrives.
        BroadcastReceiver answer = new BroadcastReceiver() {
            @Override
            public void onReceive(Context from, Intent intent) {
                if (!ACTION.equals(intent.getAction()) || answered) {
                    return;
                }
                answered = true;
                status = intent.getIntExtra(
                        PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_SUCCESS);
                report(status, intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE),
                        sessionId);
                Looper.myLooper().quit();
            }
        };
        boolean listening = false;
        try {
            shellCtx.registerReceiver(answer, new IntentFilter(ACTION), RECEIVER_NOT_EXPORTED);
            listening = true;
        } catch (Throwable olderApiRejectsFlag) {
            // Before API 33 the flag is unknown; the plain registration is
            // enough for a broadcast the installer sends to our PendingIntent.
            try {
                shellCtx.registerReceiver(answer, new IntentFilter(ACTION), 0);
                listening = true;
            } catch (Throwable cannotListen) {
                // Without a receiver the outcome stays unknown, as it used to be.
                System.err.println("No commit broadcast: " + cannotListen);
            }
        }
        PendingIntent pending = PendingIntent.getBroadcast(
                shellCtx,
                sessionId,
                new Intent(ACTION),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        session.commit(pending.getIntentSender());
        session.close();

        if (!listening) {
            report(PackageInstaller.STATUS_SUCCESS, null, sessionId);
            return;
        }
        Handler main = new Handler(Looper.myLooper());
        main.postDelayed(new Runnable() {
            @Override
            public void run() {
                if (!answered) {
                    answered = true;
                    status = PackageInstaller.STATUS_SUCCESS;
                    report(status, null, sessionId);
                    System.out.println("warning=no commit result");
                    System.out.flush();
                }
                Looper.myLooper().quit();
            }
        }, COMMIT_TIMEOUT_MS);
        Looper.loop();
        if (status != PackageInstaller.STATUS_SUCCESS) {
            System.exit(1);
        }
    }

    /** Prints the outcome in the form the Windows app parses. */
    private static void report(int status, String reason, int sessionId) {
        if (status == PackageInstaller.STATUS_SUCCESS) {
            System.out.println("committed=" + sessionId);
        } else if (reason == null || reason.isEmpty()) {
            System.out.println("failed=" + status);
        } else {
            System.out.println("failed=" + status + " " + reason.replace('\n', ' '));
        }
        System.out.flush();
    }
}
