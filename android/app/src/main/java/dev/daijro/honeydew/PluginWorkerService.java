package dev.daijro.honeydew;

import android.app.Service;
import android.content.Intent;
import android.os.Binder;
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
    private final WorkerBinder binder = new WorkerBinder();

    private static native int runWorker(
            int controlFd,
            int inputRingFd,
            int outputRingFd,
            String pluginPath,
            String pluginId,
            int sampleRate);

    public final class WorkerBinder extends Binder {
        /**
         * Transfers ownership of the three descriptors to the worker thread.
         * The control descriptor must be one end of a SOCK_SEQPACKET socket pair.
         */
        public void start(
                ParcelFileDescriptor control,
                ParcelFileDescriptor inputRing,
                ParcelFileDescriptor outputRing,
                String pluginPath,
                String pluginId,
                int sampleRate) throws IOException {
            if (control == null || inputRing == null || outputRing == null
                    || pluginPath == null || pluginPath.isEmpty()
                    || pluginId == null || pluginId.isEmpty()
                    || sampleRate <= 0) {
                throw new IllegalArgumentException("Invalid plugin worker configuration");
            }
            if (!running.compareAndSet(false, true)) {
                throw new IllegalStateException("Plugin worker is already running");
            }

            int controlFd = -1;
            int inputFd = -1;
            int outputFd = -1;
            try {
                controlFd = control.detachFd();
                inputFd = inputRing.detachFd();
                outputFd = outputRing.detachFd();
            } catch (RuntimeException error) {
                closeFd(controlFd);
                closeFd(inputFd);
                closeFd(outputFd);
                running.set(false);
                throw error;
            }

            final int c = controlFd;
            final int in = inputFd;
            final int out = outputFd;
            try {
                worker.execute(() -> {
                    try {
                        runWorker(c, in, out, pluginPath, pluginId, sampleRate);
                    } finally {
                        running.set(false);
                        stopSelf();
                    }
                });
            } catch (RuntimeException error) {
                closeFd(c);
                closeFd(in);
                closeFd(out);
                running.set(false);
                throw error;
            }
        }

        public boolean isRunning() {
            return running.get();
        }
    }

    private static void closeFd(int fd) {
        if (fd >= 0) {
            try {
                ParcelFileDescriptor.adoptFd(fd).close();
            } catch (IOException ignored) {
                // Best-effort cleanup on a failed descriptor transfer.
            }
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return binder;
    }

    @Override
    public void onDestroy() {
        worker.shutdownNow();
        super.onDestroy();
    }
}
