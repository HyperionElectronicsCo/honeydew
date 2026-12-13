package dev.daijro.honeydew;

import android.app.Application;

/** Installs crash logging in both the main app and isolated plugin-worker processes. */
public final class HoneydewApplication extends Application {
    @Override
    public void onCreate() {
        super.onCreate();
        HoneydewDiagnostics.initialize(this);
    }
}
