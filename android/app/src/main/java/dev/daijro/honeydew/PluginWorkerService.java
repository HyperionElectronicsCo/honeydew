package dev.daijro.honeydew;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;
import android.os.ParcelFileDescriptor;

import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Hosts Android CLAP, VST3 and HUPB Native plugin instances in a process separate from Honeydew's UI/audio process.
 * A fatal native plugin fault kills this service process, not the main app process.
 */
public final class PluginWorkerService extends Service {
    static {
        System.loadLibrary("honeydew");
    }

    private static final int MAX_WORKERS = 4;
    private final AtomicInteger activeWorkers = new AtomicInteger(0);
    private final ExecutorService worker = Executors.newFixedThreadPool(MAX_WORKERS);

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
        HoneydewDiagnostics.log("INFO", "PluginWorkerService.onStartCommand startId=" + startId);
        if (intent == null) {
            stopIfIdle(startId);
            return START_NOT_STICKY;
        }
        Object controlValue = intent.getParcelableExtra("control");
        Object inputValue = intent.getParcelableExtra("input");
        Object outputValue = intent.getParcelableExtra("output");
        if (!(controlValue instanceof ParcelFileDescriptor)
                || !(inputValue instanceof ParcelFileDescriptor)
                || !(outputValue instanceof ParcelFileDescriptor)) {
            stopIfIdle(startId);
            return START_NOT_STICKY;
        }
        ParcelFileDescriptor control = (ParcelFileDescriptor) controlValue;
        ParcelFileDescriptor input = (ParcelFileDescriptor) inputValue;
        ParcelFileDescriptor output = (ParcelFileDescriptor) outputValue;
        String path = intent.getStringExtra("pluginPath");
        String id = intent.getStringExtra("pluginId");
        String format = intent.getStringExtra("pluginFormat");
        int rate = intent.getIntExtra("sampleRate", 0);
        if (path == null || path.isEmpty() || id == null || id.isEmpty()
                || format == null || format.isEmpty() || rate <= 0
                || !reserveWorker()) {
            close(control);
            close(input);
            close(output);
            stopIfIdle(startId);
            return START_NOT_STICKY;
        }

        final int controlFd;
        final int inputFd;
        final int outputFd;
        try {
            HoneydewDiagnostics.log("INFO", "Preparing worker: format=" + format + ", id=" + id + ", path=" + path + ", sampleRate=" + rate);
            controlFd = control.detachFd();
            inputFd = input.detachFd();
            outputFd = output.detachFd();
        } catch (RuntimeException error) {
            close(control);
            close(input);
            close(output);
            HoneydewDiagnostics.log("ERROR", "Could not detach plugin worker descriptors", error);
            activeWorkers.decrementAndGet();
            stopIfIdle(startId);
            return START_NOT_STICKY;
        }

        try {
            worker.execute(() -> {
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
                        stopSelfResult(startId);
                    }
                }
            });
        } catch (RuntimeException error) {
            HoneydewDiagnostics.log("ERROR", "Could not schedule plugin worker " + id, error);
            closeFd(controlFd);
            closeFd(inputFd);
            closeFd(outputFd);
            if (activeWorkers.decrementAndGet() == 0) {
                stopSelfResult(startId);
            }
        }
        return START_NOT_STICKY;
    }

    private boolean reserveWorker() {
        while (true) {
            int active = activeWorkers.get();
            if (active >= MAX_WORKERS) {
                return false;
            }
            if (activeWorkers.compareAndSet(active, active + 1)) {
                return true;
            }
        }
    }

    private void stopIfIdle(int startId) {
        if (activeWorkers.get() == 0) {
            stopSelfResult(startId);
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
        if (fd >= 0) {
            close(ParcelFileDescriptor.adoptFd(fd));
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onDestroy() {
        worker.shutdownNow();
        super.onDestroy();
    }
}
