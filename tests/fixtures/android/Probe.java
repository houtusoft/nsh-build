package probe;

import android.content.*;
import android.database.Cursor;
import android.net.Uri;
import android.util.Log;

// 启动时从 JAR、AAR 资源、JNI 和独立 DEX 分别读取一段结果。
public class Probe extends ContentProvider {
    private static native String suffix();
    @Override public boolean onCreate() {
        try {
            Context context = getContext();
            System.loadLibrary("metadata_probe");
            int id = context.getResources().getIdentifier("metadata_probe", "string", context.getPackageName());
            Object value = Class.forName("probe.Indep").getMethod("run").invoke(null);
            Log.i("NSH_METADATA_TEST", Api.run() + "+" + context.getString(id) + "+" + value + "+" + suffix());
            return true;
        } catch (Exception e) {
            throw new IllegalStateException(e);
        }
    }
    public Cursor query(Uri u,String[] p,String s,String[] a,String sort) { return null; }
    public String getType(Uri u) { return null; }
    public Uri insert(Uri u,ContentValues v) { return null; }
    public int delete(Uri u,String s,String[] a) { return 0; }
    public int update(Uri u,ContentValues v,String s,String[] a) { return 0; }
}
