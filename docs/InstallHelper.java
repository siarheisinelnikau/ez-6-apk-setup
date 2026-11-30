import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.os.Looper;

import java.io.FileInputStream;
import java.io.OutputStream;

public class InstallHelper {
    public static void main(String[] args) {
        try {
            run(args);
        } catch (Throwable t) {
            System.err.println(t);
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
        // PendingIntent от имени com.android.shell (uid 2000) — иначе AMS запрещает shell'у его создавать
        Context shellCtx = ctx.createPackageContext("com.android.shell", 0);

        PackageInstaller pm = ctx.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        // Для НОВОГО пакета PMS проверяет инициатора по ro.config.default_app_installer.
        // Системный контекст даёт "android" — не проходит, поэтому явно задаём разрешённого.
        // Метод скрыт в SDK-stub, поэтому вызываем через reflection.
        try {
            params.getClass().getMethod("setInstallerPackageName", String.class)
                    .invoke(params, "com.mega.appstore");
        } catch (Exception e) {
            System.err.println("setInstallerPackageName failed: " + e);
        }
        int sessionId = pm.createSession(params);
        System.out.println("session=" + sessionId);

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

        PendingIntent receiver = PendingIntent.getBroadcast(
                shellCtx,
                0,
                new Intent("com.installhelper.INSTALL_COMPLETE"),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        session.commit(receiver.getIntentSender());
        session.close();
        System.out.println("committed=" + sessionId);
    }
}
