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
        /* HTML and e-books have no pages of their own: lay them out on A4. */
        if (fz_is_document_reflowable(d->ctx, d->doc))
            fz_layout_document(d->ctx, d->doc, 595, 842, 11);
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
    fz_var(r);
    fz_try(d->ctx) r = fz_needs_password(d->ctx, d->doc);
    fz_catch(d->ctx) r = 0;
    return r;
}

int gp_authenticate(gp_doc *d, const char *password)
{
    int r = 0;
    fz_var(r);
    fz_try(d->ctx) r = fz_authenticate_password(d->ctx, d->doc, password);
    fz_catch(d->ctx) r = 0;
    return r != 0;
}

int gp_page_count(gp_doc *d, char *err, size_t errlen)
{
    int n = -1;
    fz_var(n);
    fz_try(d->ctx) n = fz_count_pages(d->ctx, d->doc);
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return n;
}

/* Page size in PDF points. */
int gp_page_size(gp_doc *d, int number, float *w, float *h, char *err, size_t errlen)
{
    fz_page *page = NULL;
    int ok = 0;
    fz_var(ok);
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
    fz_var(ok);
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

/* Results are handed back through callbacks. Coordinates are in points from the
 * page's own top-left corner. */
typedef void (*gp_rect_cb)(void *user, float x0, float y0, float x1, float y1);
typedef void (*gp_text_cb)(void *user, const char *text);
typedef void (*gp_outline_cb)(void *user, int depth, const char *title, int page);
typedef void (*gp_link_cb)(void *user, float x0, float y0, float x1, float y1, int page,
                           const char *uri);

static void gp_walk(gp_doc *d, fz_outline *node, int depth, gp_outline_cb cb, void *user,
                    int *left)
{
    for (; node && depth < 32 && *left > 0; node = node->next) {
        int page = -1;
        if (node->page.page >= 0)
            page = fz_page_number_from_location(d->ctx, d->doc, node->page);
        (*left)--;
        cb(user, depth, node->title ? node->title : "", page);
        gp_walk(d, node->down, depth + 1, cb, user, left);
    }
}

void gp_outline(gp_doc *d, gp_outline_cb cb, void *user)
{
    fz_outline *outline = NULL;
    int left = 5000; /* a damaged file must not loop for ever */
    fz_var(outline);
    fz_try(d->ctx)
    {
        outline = fz_load_outline(d->ctx, d->doc);
        gp_walk(d, outline, 0, cb, user, &left);
    }
    fz_always(d->ctx) fz_drop_outline(d->ctx, outline);
    fz_catch(d->ctx) {}
}

void gp_links(gp_doc *d, int number, gp_link_cb cb, void *user)
{
    fz_page *page = NULL;
    fz_link *links = NULL;
    fz_var(page);
    fz_var(links);
    fz_try(d->ctx)
    {
        page = fz_load_page(d->ctx, d->doc, number);
        fz_rect r = fz_bound_page(d->ctx, page);
        links = fz_load_links(d->ctx, page);
        for (fz_link *l = links; l; l = l->next) {
            int target = -1;
            if (!l->uri)
                continue;
            if (!fz_is_external_link(d->ctx, l->uri)) {
                float x, y;
                fz_location loc = fz_resolve_link(d->ctx, d->doc, l->uri, &x, &y);
                target = fz_page_number_from_location(d->ctx, d->doc, loc);
                if (target < 0)
                    continue;
            }
            cb(user, l->rect.x0 - r.x0, l->rect.y0 - r.y0, l->rect.x1 - r.x0, l->rect.y1 - r.y0,
               target, l->uri);
        }
    }
    fz_always(d->ctx)
    {
        fz_drop_link(d->ctx, links);
        fz_drop_page(d->ctx, page);
    }
    fz_catch(d->ctx) {}
}

static void gp_quads(fz_quad *q, int n, fz_rect origin, gp_rect_cb cb, void *user)
{
    for (int i = 0; i < n; i++) {
        fz_rect r = fz_rect_from_quad(q[i]);
        cb(user, r.x0 - origin.x0, r.y0 - origin.y0, r.x1 - origin.x0, r.y1 - origin.y0);
    }
}

void gp_search(gp_doc *d, int number, const char *needle, gp_rect_cb cb, void *user)
{
    fz_page *page = NULL;
    fz_quad hits[256];
    fz_var(page);
    fz_try(d->ctx)
    {
        page = fz_load_page(d->ctx, d->doc, number);
        int n = fz_search_page(d->ctx, page, needle, NULL, hits, 256);
        gp_quads(hits, n, fz_bound_page(d->ctx, page), cb, user);
    }
    fz_always(d->ctx) fz_drop_page(d->ctx, page);
    fz_catch(d->ctx) {}
}

/* The text between two points of a page, in reading order. */
void gp_select(gp_doc *d, int number, float ax, float ay, float bx, float by, gp_rect_cb rect,
               gp_text_cb text, void *user)
{
    fz_page *page = NULL;
    fz_stext_page *stext = NULL;
    char *copied = NULL;
    fz_quad quads[512];
    fz_var(page);
    fz_var(stext);
    fz_var(copied);
    fz_try(d->ctx)
    {
        page = fz_load_page(d->ctx, d->doc, number);
        fz_rect r = fz_bound_page(d->ctx, page);
        fz_point a = fz_make_point(ax + r.x0, ay + r.y0);
        fz_point b = fz_make_point(bx + r.x0, by + r.y0);
        stext = fz_new_stext_page_from_page(d->ctx, page, NULL);
        int n = fz_highlight_selection(d->ctx, stext, a, b, quads, 512);
        gp_quads(quads, n, r, rect, user);
        copied = fz_copy_selection(d->ctx, stext, a, b, 0);
        text(user, copied);
    }
    fz_always(d->ctx)
    {
        fz_free(d->ctx, copied);
        fz_drop_stext_page(d->ctx, stext);
        fz_drop_page(d->ctx, page);
    }
    fz_catch(d->ctx) {}
}
