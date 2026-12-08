/* The only code that touches MuPDF. MuPDF reports errors with longjmp (fz_try /
 * fz_catch), which must never cross a Rust frame, so every call is caught here. */
#include <mupdf/fitz.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    fz_context *ctx;
    fz_document *doc;
} gp_doc;

static void gp_error(char *err, size_t n, const char *msg)
{
    if (err && n)
        snprintf(err, n, "%s", msg);
}

static void gp_quiet(void *user, const char *message)
{
    (void)user;
    (void)message;
}

void gp_close(gp_doc *d)
{
    if (!d)
        return;
    fz_drop_document(d->ctx, d->doc);
    fz_drop_context(d->ctx);
    free(d);
}

/* `store` caps MuPDF's cache of decoded images and fonts, in bytes. */
gp_doc *gp_open(const char *path, size_t store, char *err, size_t errlen)
{
    gp_doc *d = calloc(1, sizeof *d);
    if (!d || !(d->ctx = fz_new_context(NULL, NULL, store))) {
        free(d);
        gp_error(err, errlen, "out of memory");
        return NULL;
    }
    fz_set_warning_callback(d->ctx, gp_quiet, NULL);
    fz_set_error_callback(d->ctx, gp_quiet, NULL);
    fz_try(d->ctx)
    {
        fz_register_document_handlers(d->ctx);
        d->doc = fz_open_document(d->ctx, path);
    }
    fz_catch(d->ctx)
    {
        gp_error(err, errlen, fz_caught_message(d->ctx));
        gp_close(d);
        return NULL;
    }
    return d;
}

int gp_needs_password(gp_doc *d)
{
    int r = 0;
    fz_try(d->ctx) r = fz_needs_password(d->ctx, d->doc);
    fz_catch(d->ctx) r = 0;
    return r;
}

int gp_authenticate(gp_doc *d, const char *password)
{
    int r = 0;
    fz_try(d->ctx) r = fz_authenticate_password(d->ctx, d->doc, password);
    fz_catch(d->ctx) r = 0;
    return r != 0;
}

int gp_page_count(gp_doc *d, char *err, size_t errlen)
{
    int n = -1;
    fz_try(d->ctx) n = fz_count_pages(d->ctx, d->doc);
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return n;
}

/* Page size in PDF points. */
int gp_page_size(gp_doc *d, int number, float *w, float *h, char *err, size_t errlen)
{
    fz_page *page = NULL;
    int ok = 0;
    fz_var(page);
    fz_try(d->ctx)
    {
        page = fz_load_page(d->ctx, d->doc, number);
        fz_rect r = fz_bound_page(d->ctx, page);
        *w = r.x1 - r.x0;
        *h = r.y1 - r.y0;
        ok = 1;
    }
    fz_always(d->ctx) fz_drop_page(d->ctx, page);
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}

/* Draw a page, annotations included, into a caller-owned `width` x `height`
 * buffer of premultiplied BGRA (cairo's ARGB32 on little-endian), white paper. */
int gp_render(gp_doc *d, int number, float scale, unsigned char *samples, int width, int height,
              char *err, size_t errlen)
{
    fz_page *page = NULL;
    fz_pixmap *pix = NULL;
    fz_device *dev = NULL;
    int ok = 0;
    fz_var(page);
    fz_var(pix);
    fz_var(dev);
    fz_try(d->ctx)
    {
        page = fz_load_page(d->ctx, d->doc, number);
        fz_rect r = fz_bound_page(d->ctx, page);
        fz_matrix m = fz_pre_translate(fz_scale(scale, scale), -r.x0, -r.y0);
        pix = fz_new_pixmap_with_data(d->ctx, fz_device_bgr(d->ctx), width, height, NULL, 1,
                                      width * 4, samples);
        fz_clear_pixmap_with_value(d->ctx, pix, 255);
        dev = fz_new_draw_device(d->ctx, fz_identity, pix);
        fz_run_page(d->ctx, page, dev, m, NULL);
        fz_close_device(d->ctx, dev);
        ok = 1;
    }
    fz_always(d->ctx)
    {
        fz_drop_device(d->ctx, dev);
        fz_drop_pixmap(d->ctx, pix);
        fz_drop_page(d->ctx, page);
    }
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}
