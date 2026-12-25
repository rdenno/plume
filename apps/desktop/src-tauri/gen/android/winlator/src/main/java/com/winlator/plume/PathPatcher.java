package com.winlator.plume;

import java.io.FilterOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

/**
 * Winlator's system files (Wine, Box64, glibc, drivers) are built for one location,
 * {@code /data/data/com.winlator/files/rootfs}: the ELF interpreter, library paths and config
 * files all name it. Plume keeps them at {@code /data/data/dev.plume.launcher/rootfs}, which is
 * exactly as long, so every occurrence can be rewritten in place while the files are unpacked
 * without moving a single byte of the files around it.
 */
public final class PathPatcher {
    public static final String WINLATOR_ROOT = "/data/data/com.winlator/files/rootfs";
    public static final String PLUME_PACKAGE = "dev.plume.launcher";
    public static final String PLUME_ROOT = "/data/data/" + PLUME_PACKAGE + "/rootfs";

    private static final byte[] FROM = WINLATOR_ROOT.getBytes(StandardCharsets.US_ASCII);
    private static final byte[] TO = PLUME_ROOT.getBytes(StandardCharsets.US_ASCII);

    static {
        if (FROM.length != TO.length) throw new AssertionError("paths must be the same length");
    }

    private PathPatcher() {}

    /** A symbolic link's target, rewritten. */
    public static String patch(String text) {
        return text == null ? null : text.replace(WINLATOR_ROOT, PLUME_ROOT);
    }

    /** Wrap {@code out} so that everything written through it is rewritten. */
    public static OutputStream wrap(OutputStream out) {
        return new Replacing(out);
    }

    /** Rewrites FROM to TO in a byte stream, also where an occurrence spans two writes. */
    private static final class Replacing extends FilterOutputStream {
        private byte[] carry = new byte[0];

        Replacing(OutputStream out) {
            super(out);
        }

        @Override
        public void write(int b) throws IOException {
            write(new byte[]{(byte)b}, 0, 1);
        }

        @Override
        public void write(byte[] b, int off, int len) throws IOException {
            if (len <= 0) return;
            byte[] work = new byte[carry.length + len];
            System.arraycopy(carry, 0, work, 0, carry.length);
            System.arraycopy(b, off, work, carry.length, len);

            int n = work.length;
            int last = n - FROM.length;
            byte first = FROM[0];
            for (int i = 0; i <= last; i++) {
                if (work[i] != first) continue;
                if (matchesAt(work, i)) {
                    System.arraycopy(TO, 0, work, i, TO.length);
                    i += FROM.length - 1;
                }
            }

            // The tail may hold the start of an occurrence that the next write completes.
            int keep = Math.min(FROM.length - 1, n);
            out.write(work, 0, n - keep);
            carry = new byte[keep];
            System.arraycopy(work, n - keep, carry, 0, keep);
        }

        private static boolean matchesAt(byte[] work, int at) {
            for (int j = 1; j < FROM.length; j++) {
                if (work[at + j] != FROM[j]) return false;
            }
            return true;
        }

        @Override
        public void flush() throws IOException {
            out.flush();
        }

        @Override
        public void close() throws IOException {
            try {
                if (carry.length > 0) out.write(carry);
                carry = new byte[0];
                out.flush();
            }
            finally {
                out.close();
            }
        }
    }
}
