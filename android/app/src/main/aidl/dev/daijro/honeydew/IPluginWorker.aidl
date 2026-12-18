package dev.daijro.honeydew;

import android.os.ParcelFileDescriptor;

interface IPluginWorker {
    void startWorker(
        in ParcelFileDescriptor control,
        in ParcelFileDescriptor input,
        in ParcelFileDescriptor output,
        String pluginPath,
        String pluginId,
        String pluginFormat,
        int sampleRate
    );
}
