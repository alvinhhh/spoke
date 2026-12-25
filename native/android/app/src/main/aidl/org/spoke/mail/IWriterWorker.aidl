package org.spoke.mail;

import android.os.ParcelFileDescriptor;
import org.spoke.mail.IWriterCallback;

oneway interface IWriterWorker {
    void generate(in ParcelFileDescriptor model, boolean usePrefill64, String instructions, String prompt, IWriterCallback callback);
    void cancel();
}
