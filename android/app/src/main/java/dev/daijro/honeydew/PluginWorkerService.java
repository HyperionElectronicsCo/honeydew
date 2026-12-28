package dev.daijro.honeydew;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;
import android.os.ParcelFileDescriptor;
import android.util.Log;

import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Hosts Android CLAP, VST3 and HUPB Native plugin instances in a process separate from Honeydew's UI/audio process.
 * File descriptors arrive over the bound Binder interface; Android does not permit them in startService Intent extras.
 */
public final class PluginWorkerService extends Service {
    static {
        System.loadLibrary("honeydew");
    }

    private static final int MAX_WORKERS = 4;
    private final AtomicInteger activeWorkers = new AtomicInteger(0);
    private final AtomicInteger latestStartId = new AtomicInteger(0);
    private final ExecutorService worker = Executors.newFixedThreadPool(MAX_WORKERS);

    private final IPluginWorker.Stub binder = new IPluginWorker.Stub() {
        @Override
        public void startWorker(
                ParcelFileDescriptor control,
                ParcelFileDescriptor input,
                ParcelFileDescriptor output,
                String path,
                String id,
                String format,
                int rate) {
            PluginWorkerService.this.startWorker(control, input, output, path, id, format, rate);
        }
    };

    private static native int runWorker(
            int controlFd,
            int inputRingFd,
            int outputRingFd,
            String pluginPath,
            String pluginId,
            String pluginFormat,
            int sampleRate);

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        latestStartId.set(startId);
        HoneydewDiagnostics.log("INFO", "PluginWorkerService started startId=" + startId);
        return START_NOT_STICKY;
    }

    private void startWorker(
            ParcelFileDescriptor control,
            ParcelFileDescriptor input,
            ParcelFileDescriptor output,
            String path,
            String id,
            String format,
            int rate) {
        if (control == null || input == null || output == null
                || path == null || path.isEmpty() || id == null || id.isEmpty()
                || format == null || format.isEmpty() || rate <= 0
                || !reserveWorker()) {
            close(control);
            close(input);
            close(output);
            HoneydewDiagnostics.log("ERROR", "Rejected invalid plugin worker request");
            stopIfIdle();
            return;
        }

        final int controlFd;
        final int inputFd;
        final int outputFd;
        try {
            HoneydewDiagnostics.log("INFO", "Preparing worker: format=" + format + ", id=" + id
                    + ", path=" + path + ", sampleRate=" + rate);
            controlFd = control.detachFd();
            inputFd = input.detachFd();
            outputFd = output.detachFd();
        } catch (RuntimeException error) {
            close(control);
            close(input);
            close(output);
            HoneydewDiagnostics.log("ERROR", "Could not detach plugin worker descriptors", error);
            activeWorkers.decrementAndGet();
            stopIfIdle();
            return;
        }

        try {
            worker.execute(() -> {
                try {
                    android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_AUDIO);
                } catch (Throwable ignored) {}
                HoneydewDiagnostics.log("INFO", "Native worker entering plugin loader: " + id);
                try {
                    int result = runWorker(controlFd, inputFd, outputFd, path, id, format, rate);
                    HoneydewDiagnostics.log("INFO", "Native worker returned for " + id + " with code " + result);
                } catch (RuntimeException | Error error) {
                    HoneydewDiagnostics.log("ERROR", "Uncaught Java/JNI failure while running plugin " + id, error);
                    throw error;
                } finally {
                    closeFd(controlFd);
                    closeFd(inputFd);
                    closeFd(outputFd);
                    if (activeWorkers.decrementAndGet() == 0) {
                        stopIfIdle();
                    }
                }
            });
        } catch (RuntimeException error) {
            HoneydewDiagnostics.log("ERROR", "Could not schedule plugin worker " + id, error);
            closeFd(controlFd);
            closeFd(inputFd);
            closeFd(outputFd);
            activeWorkers.decrementAndGet();
            stopIfIdle();
        }
    }

    private boolean reserveWorker() {
        while (true) {
            int active = activeWorkers.get();
            if (active >= MAX_WORKERS) return false;
            if (activeWorkers.compareAndSet(active, active + 1)) return true;
        }
    }

    private void stopIfIdle() {
        if (activeWorkers.get() == 0) {
            int startId = latestStartId.get();
            if (startId != 0) stopSelfResult(startId);
        }
    }

    private static void close(ParcelFileDescriptor descriptor) {
        if (descriptor != null) {
            try {
                descriptor.close();
            } catch (IOException ignored) {
                // Best-effort cleanup.
            }
        }
    }

    private static void closeFd(int fd) {
        if (fd >= 0) close(ParcelFileDescriptor.adoptFd(fd));
    }

    @Override
    public IBinder onBind(Intent intent) {
        HoneydewDiagnostics.log("INFO", "Plugin worker Binder client connected");
        return binder;
    }

    @Override
    public boolean onUnbind(Intent intent) {
        HoneydewDiagnostics.log("INFO", "Plugin worker Binder client disconnected");
        return false;
    }

    @Override
    public void onDestroy() {
        worker.shutdownNow();
        HoneydewDiagnostics.log("INFO", "PluginWorkerService destroyed");
        super.onDestroy();
    }
}
