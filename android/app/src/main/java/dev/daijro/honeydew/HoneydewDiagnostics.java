package dev.daijro.honeydew;

import android.app.ActivityManager;
import android.app.Application;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;

/** Writes one shared diagnostics file for each app session, including isolated worker-process entries. */
public final class HoneydewDiagnostics {
    private static final String TAG = "HoneydewDiagnostics";
    private static final String DEFAULT_FILE_NAME = "Honeydew-Diagnostics.log";
    private static final String PREFS = "honeydew_diagnostics";
    private static final String SESSION_FILE_KEY = "session_file";
    private static final Object LOCK = new Object();
    private static volatile Context appContext;
    private static volatile String fileName = DEFAULT_FILE_NAME;
    private static Thread.UncaughtExceptionHandler previousHandler;

    private HoneydewDiagnostics() {}

    public static void initialize(Context context) {
        appContext = context.getApplicationContext();
        synchronized (LOCK) {
            Context app = appContext;
            String processName = currentProcessName(app);
            if (app.getPackageName().equals(processName)) {
                // Only the main process begins a session. The isolated worker process reuses this name.
                fileName = "Honeydew-Diagnostics-"
                        + new SimpleDateFormat("yyyyMMdd-HHmmss-SSS", Locale.US).format(new Date())
                        + ".log";
                app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                        .edit().putString(SESSION_FILE_KEY, fileName).commit();
            } else {
                fileName = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                        .getString(SESSION_FILE_KEY, DEFAULT_FILE_NAME);
            }
            if (previousHandler == null) {
                previousHandler = Thread.getDefaultUncaughtExceptionHandler();
                Thread.setDefaultUncaughtExceptionHandler((thread, error) -> {
                    log("FATAL", "Uncaught exception on thread " + thread.getName(), error);
                    if (previousHandler != null) previousHandler.uncaughtException(thread, error);
                });
            }
        }
        log("INFO", "Diagnostics logger initialized in process " + android.os.Process.myPid()
                + " using " + fileName);
    }

    private static String currentProcessName(Context context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return Application.getProcessName();
        }
        ActivityManager manager = (ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
        if (manager != null) {
            for (ActivityManager.RunningAppProcessInfo process : manager.getRunningAppProcesses()) {
                if (process.pid == android.os.Process.myPid()) return process.processName;
            }
        }
        return context.getPackageName();
    }

    public static void log(String level, String message) {
        log(level, message, null);
    }

    public static void log(String level, String message, Throwable error) {
        StringBuilder entry = new StringBuilder();
        synchronized (LOCK) {
            entry.append(new SimpleDateFormat("yyyy-MM-dd HH:mm:ss.SSS", Locale.US).format(new Date()))
                    .append(" [").append(level).append("] ")
                    .append(message == null ? "" : message).append('\n');
            if (error != null) {
                StringWriter trace = new StringWriter();
                error.printStackTrace(new PrintWriter(trace));
                entry.append(trace).append('\n');
            }
            String value = entry.toString();
            if ("ERROR".equals(level) || "FATAL".equals(level)) Log.e(TAG, value);
            else Log.i(TAG, value);
            try {
                write(value);
            } catch (Exception writeError) {
                Log.e(TAG, "Could not write diagnostics file", writeError);
            }
        }
    }

    private static void write(String value) throws Exception {
        Context context = appContext;
        if (context == null) return;
        String sessionFileName = fileName;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ContentResolver resolver = context.getContentResolver();
            Uri collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI;
            Uri file = null;
            String[] columns = {MediaStore.Downloads._ID};
            String selection = MediaStore.Downloads.DISPLAY_NAME + "=? AND "
                    + MediaStore.Downloads.RELATIVE_PATH + "=?";
            try (Cursor cursor = resolver.query(collection, columns, selection,
                    new String[] {sessionFileName, Environment.DIRECTORY_DOWNLOADS + "/"}, null)) {
                if (cursor != null && cursor.moveToFirst()) {
                    file = Uri.withAppendedPath(collection, cursor.getString(0));
                }
            }
            if (file == null) {
                ContentValues values = new ContentValues();
                values.put(MediaStore.Downloads.DISPLAY_NAME, sessionFileName);
                values.put(MediaStore.Downloads.MIME_TYPE, "text/plain");
                values.put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS);
                file = resolver.insert(collection, values);
            }
            if (file == null) throw new java.io.IOException("Downloads provider did not create the log file");
            try (OutputStream out = resolver.openOutputStream(file, "wa")) {
                if (out == null) throw new java.io.IOException("Downloads provider returned no output stream");
                out.write(value.getBytes(java.nio.charset.StandardCharsets.UTF_8));
                out.flush();
            }
        } else {
            File directory = context.getExternalFilesDir(Environment.DIRECTORY_DOCUMENTS);
            if (directory == null) directory = context.getFilesDir();
            if (!directory.isDirectory() && !directory.mkdirs()) {
                throw new java.io.IOException("Cannot create diagnostics directory " + directory);
            }
            try (OutputStream out = new FileOutputStream(new File(directory, sessionFileName), true)) {
                out.write(value.getBytes(java.nio.charset.StandardCharsets.UTF_8));
                out.flush();
            }
        }
    }
}
