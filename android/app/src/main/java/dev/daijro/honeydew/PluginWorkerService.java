package dev.daijro.honeydew;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;
import android.os.ParcelFileDescriptor;

import java.io.IOException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Hosts one third-party native plugin in a process separate from Honeydew's UI/audio process.
 * A fatal native plugin fault kills this service process, not the main app process.
 */
public final class PluginWorkerService extends Service {
    static {
        System.loadLibrary("honeydew");
    }

    private final AtomicBoolean running = new AtomicBoolean(false);
    private final ExecutorService worker = Executors.newSingleThreadExecutor();

    private static native int runWorker(
            int controlFd,
            int inputRingFd,
            int outputRingFd,
            String pluginPath,
            String pluginId,
            int sampleRate);

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null) {
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        Object controlValue = intent.getParcelableExtra("control");
        Object inputValue = intent.getParcelableExtra("input");
        Object outputValue = intent.getParcelableExtra("output");
        if (!(controlValue instanceof ParcelFileDescriptor)
                || !(inputValue instanceof ParcelFileDescriptor)
                || !(outputValue instanceof ParcelFileDescriptor)) {
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        ParcelFileDescriptor control = (ParcelFileDescriptor) controlValue;
        ParcelFileDescriptor input = (ParcelFileDescriptor) inputValue;
        ParcelFileDescriptor output = (ParcelFileDescriptor) outputValue;
        String path = intent.getStringExtra("pluginPath");
        String id = intent.getStringExtra("pluginId");
        int rate = intent.getIntExtra("sampleRate", 0);
        if (path == null || path.isEmpty() || id == null || id.isEmpty() || rate <= 0
                || !running.compareAndSet(false, true)) {
            close(control);
            close(input);
            close(output);
            stopSelf(startId);
            return START_NOT_STICKY;
        }

        final int controlFd;
        final int inputFd;
        final int outputFd;
        try {
            controlFd = control.detachFd();
            inputFd = input.detachFd();
            outputFd = output.detachFd();
        } catch (RuntimeException error) {
            close(control);
            close(input);
            close(output);
            running.set(false);
            stopSelf(startId);
            return START_NOT_STICKY;
        }

        try {
            worker.execute(() -> {
                try {
                    runWorker(controlFd, inputFd, outputFd, path, id, rate);
                } finally {
                    closeFd(controlFd);
                    closeFd(inputFd);
                    closeFd(outputFd);
                    running.set(false);
                    stopSelf(startId);
                }
            });
        } catch (RuntimeException error) {
            closeFd(controlFd);
            closeFd(inputFd);
            closeFd(outputFd);
            running.set(false);
            stopSelf(startId);
        }
        return START_NOT_STICKY;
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
