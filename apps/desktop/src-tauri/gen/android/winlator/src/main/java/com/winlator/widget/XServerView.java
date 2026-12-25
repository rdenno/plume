package com.winlator.widget;

import android.annotation.SuppressLint;
import android.content.Context;
import android.opengl.GLSurfaceView;
import android.view.SurfaceHolder;
import android.view.ViewGroup;
import android.widget.FrameLayout;

import com.winlator.renderer.GLRenderer;
import com.winlator.xserver.XServer;

import java.util.ArrayList;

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

    /**
     * Before Android 14, GLSurfaceView keeps only the newest "draw finished" callback: a second
     * redraw request that arrives before the GL thread has drawn replaces the first, which then
     * never runs. The window keeps waiting for it and is never shown (a freeform window that is
     * laid out several times as it opens, as in the Steam Frame's Android container, stays on its
     * splash screen forever). Newer Android chains the callbacks; this does the same here, by
     * handing GLSurfaceView one callback that runs every request still waiting.
     */
    private final ArrayList<Runnable> pendingDrawFinished = new ArrayList<>();

    @Override
    public void surfaceRedrawNeededAsync(SurfaceHolder holder, Runnable finishDrawing) {
        synchronized (pendingDrawFinished) {
            pendingDrawFinished.add(finishDrawing);
        }
        super.surfaceRedrawNeededAsync(holder, this::runPendingDrawFinished);
    }

    private void runPendingDrawFinished() {
        ArrayList<Runnable> callbacks;
        synchronized (pendingDrawFinished) {
            callbacks = new ArrayList<>(pendingDrawFinished);
            pendingDrawFinished.clear();
        }
        for (Runnable callback : callbacks) callback.run();
    }

    public GLRenderer getRenderer() {
        return renderer;
    }
}
