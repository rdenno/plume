package com.winlator.widget;

import android.annotation.SuppressLint;
import android.content.Context;
import android.opengl.GLSurfaceView;
import android.util.Log;
import android.view.SurfaceHolder;
import android.view.ViewGroup;
import android.widget.FrameLayout;

import com.winlator.renderer.GLRenderer;
import com.winlator.xserver.XServer;

@SuppressLint("ViewConstructor")
public class XServerView extends GLSurfaceView {
    private final GLRenderer renderer;

    public XServerView(Context context, XServer xServer) {
        super(context);
        setLayoutParams(new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        setEGLContextClientVersion(3);
        setEGLConfigChooser(8, 8, 8, 8, 0, 0);
        setPreserveEGLContextOnPause(true);
        renderer = new GLRenderer(this, xServer);
        setRenderer(renderer);
        setRenderMode(RENDERMODE_WHEN_DIRTY);
    }

    // DEBUG (Lepton): trace the surface callbacks that gate the window's first draw.
    private static final String TAG = "PlumeXView";
    @Override public void surfaceCreated(SurfaceHolder h) { Log.i(TAG, "surfaceCreated"); super.surfaceCreated(h); }
    @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int ht) { Log.i(TAG, "surfaceChanged "+w+"x"+ht); super.surfaceChanged(h, f, w, ht); }
    @Override public void surfaceDestroyed(SurfaceHolder h) { Log.i(TAG, "surfaceDestroyed"); super.surfaceDestroyed(h); }
    @Override public void surfaceRedrawNeededAsync(SurfaceHolder h, Runnable finish) {
        Log.i(TAG, "surfaceRedrawNeededAsync");
        super.surfaceRedrawNeededAsync(h, () -> { Log.i(TAG, "draw finished reported"); finish.run(); });
    }
    @Override public void onPause() { Log.i(TAG, "onPause"); super.onPause(); }
    @Override public void onResume() { Log.i(TAG, "onResume"); super.onResume(); }
    @Override protected void onWindowVisibilityChanged(int v) { Log.i(TAG, "windowVisibility "+v); super.onWindowVisibilityChanged(v); }
    @Override protected void onAttachedToWindow() { Log.i(TAG, "attached"); super.onAttachedToWindow(); }
    @Override protected void onDetachedFromWindow() { Log.i(TAG, "detached"); super.onDetachedFromWindow(); }
    @Override protected void onSizeChanged(int w, int h, int ow, int oh) { Log.i(TAG, "size "+w+"x"+h); super.onSizeChanged(w, h, ow, oh); }

    public GLRenderer getRenderer() {
        return renderer;
    }
}
