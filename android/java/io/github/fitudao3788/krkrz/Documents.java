package io.github.fitudao3788.krkrz;

import android.content.ContentResolver;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.DocumentsContract.Document;
import android.util.Log;

/** 選んだフォルダーの中身を、アドレスで読む。うまくいかなければ null を返す。 */
final class Documents {
    private static final String TAG = "krkrz-rs";

    private final ContentResolver resolver;

    Documents(ContentResolver resolver) {
        this.resolver = resolver;
    }

    /** 中にあるものを 1 行ずつ返す。アドレス、種類、更新時刻、名前の順。 */
    String list(String folder) {
        Uri address = Uri.parse(folder);
        Uri content = DocumentsContract.buildChildDocumentsUriUsingTree(
                address, DocumentsContract.getDocumentId(address));
        String[] columns = {
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_LAST_MODIFIED,
            Document.COLUMN_DISPLAY_NAME,
        };
        StringBuilder list = new StringBuilder();
        try (Cursor item = resolver.query(content, columns, null, null, null)) {
            while (item != null && item.moveToNext()) {
                boolean isFolder = Document.MIME_TYPE_DIR.equals(item.getString(1));
                list.append(DocumentsContract.buildDocumentUriUsingTree(address, item.getString(0)))
                        .append(isFolder ? "\tfolder\t" : "\tfile\t")
                        .append(item.getLong(2))
                        .append('\t')
                        .append(item.getString(3))
                        .append('\n');
            }
            return item == null ? null : list.toString();
        } catch (RuntimeException error) {
            return failed(error);
        }
    }

    String nameOf(String address) {
        String[] columns = {Document.COLUMN_DISPLAY_NAME};
        try (Cursor item = resolver.query(Uri.parse(address), columns, null, null, null)) {
            return item != null && item.moveToFirst() ? item.getString(0) : null;
        } catch (RuntimeException error) {
            return failed(error);
        }
    }

    /** ファイルを読むために開き、その番号の持ち主を呼び出し側に移す。 */
    String open(String file) {
        try (ParcelFileDescriptor open = resolver.openFileDescriptor(Uri.parse(file), "r")) {
            return open == null ? null : String.valueOf(open.detachFd());
        } catch (Exception error) {
            return failed(error);
        }
    }

    private static String failed(Exception error) {
        Log.w(TAG, error);
        return null;
    }
}
