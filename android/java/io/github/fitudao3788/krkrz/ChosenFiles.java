package io.github.fitudao3788.krkrz;

import android.content.Context;
import android.net.Uri;
import android.os.FileObserver;
import android.util.Log;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;

/** 利用者が選んだファイルの写し。スクリプトは写しをパスで読み書きし、書いたものは元のファイルに移す。 */
final class ChosenFiles {
    private final Context context;
    private final File folder;
    private final List<Saved> saved = new ArrayList<>();

    ChosenFiles(Context context) {
        this.context = context;
        folder = new File(context.getCacheDir(), "chosen");
        // 前に遊んだときの写しは、もう使わない。
        File[] old = folder.listFiles();
        for (File place : old == null ? new File[0] : old) {
            File[] copies = place.listFiles();
            for (File copy : copies == null ? new File[0] : copies) {
                copy.delete();
            }
            place.delete();
        }
    }

    /** 同じ名前のファイルを選んでも混ざらないように、1 つずつ別のフォルダーに置く。 */
    private File place(String name) throws IOException {
        File place = new File(folder, String.valueOf(System.nanoTime()));
        if (!place.mkdirs()) {
            throw new IOException(place + " を作れません");
        }
        return new File(place, name == null ? "file" : name.replace('/', '_'));
    }

    String copyIn(Uri file, String name) throws IOException {
        File copy = place(name);
        try (InputStream from = context.getContentResolver().openInputStream(file);
                OutputStream to = new FileOutputStream(copy)) {
            copy(from, to);
        }
        return copy.getPath();
    }

    String prepareToSave(Uri file, String name) throws IOException {
        Saved added = new Saved(place(name), file);
        synchronized (saved) {
            saved.add(added);
        }
        added.startWatching();
        return added.copy.getPath();
    }

    /** まだ移していないものを移す。 */
    void sendBack() {
        synchronized (saved) {
            saved.forEach(Saved::sendBack);
        }
    }

    private static void copy(InputStream from, OutputStream to) throws IOException {
        byte[] buffer = new byte[1 << 16];
        for (int count = from.read(buffer); count >= 0; count = from.read(buffer)) {
            to.write(buffer, 0, count);
        }
    }

    @SuppressWarnings("deprecation")
    private final class Saved extends FileObserver {
        final File copy;
        private final Uri file;
        private long sent;

        Saved(File copy, Uri file) {
            super(copy.getParent(), CLOSE_WRITE | MOVED_TO);
            this.copy = copy;
            this.file = file;
        }

        @Override
        public void onEvent(int event, String name) {
            if (copy.getName().equals(name)) {
                sent = 0;
                sendBack();
            }
        }

        synchronized void sendBack() {
            long modified = copy.lastModified();
            if (modified == sent) {
                return;
            }
            try (InputStream from = new FileInputStream(copy);
                    OutputStream to = context.getContentResolver().openOutputStream(file, "wt")) {
                ChosenFiles.copy(from, to);
                sent = modified;
            } catch (IOException | RuntimeException error) {
                Log.w("krkrz-rs", error);
            }
        }
    }
}
