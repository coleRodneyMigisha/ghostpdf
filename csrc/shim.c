/* The only code that touches MuPDF. MuPDF reports errors with longjmp (fz_try /
 * fz_catch), which must never cross a Rust frame, so every call is caught here. */
#include <mupdf/fitz.h>
#include <mupdf/pdf.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    fz_context *ctx;
    fz_document *doc;
    size_t used, limit; /* bytes MuPDF holds for this document, and may hold */
} gp_doc;

/* MuPDF copies some strings once per use, so a small damaged file can ask for
 * gigabytes. Past the ceiling it gets an error, which it handles, instead of
 * the machine running out. Each block is preceded by its size. */
#define GP_HEAD 16

static void *gp_resize(void *user, void *old, size_t n)
{
    gp_doc *d = user;
    size_t *block = old ? (size_t *)((char *)old - GP_HEAD) : NULL;
    size_t was = block ? *block : 0;
    if (n > was && n - was > d->limit - d->used)
        return NULL;
    block = realloc(block, n + GP_HEAD);
    if (!block)
        return NULL;
    *block = n;
    d->used += n - was;
    return (char *)block + GP_HEAD;
}

static void *gp_alloc(void *user, size_t n)
{
    return gp_resize(user, NULL, n);
}

static void gp_free(void *user, void *old)
{
    gp_doc *d = user;
    if (!old)
        return;
    size_t *block = (size_t *)((char *)old - GP_HEAD);
    d->used -= *block;
    free(block);
}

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

/* `store` caps MuPDF's cache of decoded images and fonts, in bytes. With `data`,
 * the PDF is read from a copy of those bytes and `path` is not touched. */
gp_doc *gp_open(const char *path, const unsigned char *data, size_t len, size_t store,
                size_t limit, char *err, size_t errlen)
{
    gp_doc *d = calloc(1, sizeof *d);
    fz_alloc_context alloc = { d, gp_alloc, gp_resize, gp_free };
    if (d)
        d->limit = limit + len; /* the copy of `data` is not the file's doing */
    if (!d || !(d->ctx = fz_new_context(&alloc, NULL, store))) {
        free(d);
        gp_error(err, errlen, "out of memory");
        return NULL;
    }
    fz_set_warning_callback(d->ctx, gp_quiet, NULL);
    fz_set_error_callback(d->ctx, gp_quiet, NULL);
    fz_buffer *buffer = NULL;
    fz_var(buffer);
    fz_try(d->ctx)
    {
        fz_register_document_handlers(d->ctx);
        if (data) {
            buffer = fz_new_buffer_from_copied_data(d->ctx, data, len);
            d->doc = fz_open_document_with_buffer(d->ctx, "application/pdf", buffer);
        } else {
            d->doc = fz_open_document(d->ctx, path);
        }
        /* HTML and e-books have no pages of their own: lay them out on A4. */
        if (fz_is_document_reflowable(d->ctx, d->doc))
            fz_layout_document(d->ctx, d->doc, 595, 842, 11);
    }
    fz_always(d->ctx) fz_drop_buffer(d->ctx, buffer);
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

/* ---- page edits, on the copy in memory ---- */

static pdf_document *gp_pdf(gp_doc *d)
{
    pdf_document *pdf = pdf_specifics(d->ctx, d->doc);
    if (!pdf)
        fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "page editing works on PDF files only");
    return pdf;
}

/* MuPDF's page copy leaves annotations behind, so bring them over: highlights,
 * notes, drawings and the like. Links and popups point at pages of the source
 * and are not copied. */
static void gp_copy_marks(fz_context *ctx, pdf_graft_map *map, pdf_document *dst, int to,
                          pdf_document *src, int from)
{
    pdf_obj *annots = pdf_dict_get(ctx, pdf_lookup_page_obj(ctx, src, from), PDF_NAME(Annots));
    pdf_obj *page = pdf_lookup_page_obj(ctx, dst, to);
    int n = pdf_array_len(ctx, annots);
    for (int i = 0; i < n; i++) {
        pdf_obj *annot = pdf_array_get(ctx, annots, i);
        pdf_obj *type = pdf_dict_get(ctx, annot, PDF_NAME(Subtype));
        if (pdf_name_eq(ctx, type, PDF_NAME(Link)) || pdf_name_eq(ctx, type, PDF_NAME(Popup))
            || pdf_name_eq(ctx, type, PDF_NAME(Widget)))
            continue;
        pdf_obj *copy = NULL, *grafted = NULL, *ref = NULL;
        fz_var(copy);
        fz_var(grafted);
        fz_var(ref);
        fz_try(ctx)
        {
            copy = pdf_copy_dict(ctx, annot);
            pdf_dict_del(ctx, copy, PDF_NAME(P));
            pdf_dict_del(ctx, copy, PDF_NAME(Popup));
            pdf_dict_del(ctx, copy, PDF_NAME(Parent));
            pdf_dict_del(ctx, copy, PDF_NAME(IRT));
            grafted = pdf_graft_mapped_object(ctx, map, copy);
            ref = pdf_add_object(ctx, dst, grafted);
            pdf_dict_put(ctx, ref, PDF_NAME(P), page);
            pdf_obj *list = pdf_dict_get(ctx, page, PDF_NAME(Annots));
            if (!list)
                list = pdf_dict_put_array(ctx, page, PDF_NAME(Annots), 4);
            pdf_array_push(ctx, list, ref);
        }
        fz_always(ctx)
        {
            pdf_drop_obj(ctx, copy);
            pdf_drop_obj(ctx, grafted);
            pdf_drop_obj(ctx, ref);
        }
        fz_catch(ctx) fz_rethrow(ctx);
    }
}

#define GP_MOST_FIELDS (1 << 20)

/* MuPDF walks a form's fields, up by /Parent and down by /Kids, when pages move
 * or a field is filled. A family that loops, or nests without end, would hang it
 * or overflow the stack and end the program. */
static void gp_check_fields(fz_context *ctx, pdf_obj *fields, int depth, int *left);

static void gp_check_field(fz_context *ctx, pdf_obj *field, int depth, int *left)
{
    /* `left` stops a family that lists each child twice at every level. */
    if (depth > 64 || --*left < 0 || pdf_mark_obj(ctx, field))
        fz_throw(ctx, FZ_ERROR_FORMAT, "the file's form is damaged");
    fz_try(ctx)
        gp_check_fields(ctx, pdf_dict_get(ctx, field, PDF_NAME(Kids)), depth + 1, left);
    fz_always(ctx)
        pdf_unmark_obj(ctx, field);
    fz_catch(ctx)
        fz_rethrow(ctx);
}

static void gp_check_fields(fz_context *ctx, pdf_obj *fields, int depth, int *left)
{
    int n = pdf_array_len(ctx, fields);
    for (int i = 0; i < n; i++)
        gp_check_field(ctx, pdf_array_get(ctx, fields, i), depth, left);
}

/* The family `widget` belongs to. `seen` saves walking a large one once for
 * each of its widgets. */
static void gp_check_family(fz_context *ctx, pdf_obj *widget, pdf_mark_bits *seen, int *left)
{
    pdf_obj *top = widget;
    pdf_obj *up;
    for (int i = 0; (up = pdf_dict_get(ctx, top, PDF_NAME(Parent))) != NULL; i++) {
        if (i >= 64)
            fz_throw(ctx, FZ_ERROR_FORMAT, "the file's form is damaged");
        top = up;
    }
    if (top != widget && pdf_dict_get(ctx, widget, PDF_NAME(Kids)))
        gp_check_field(ctx, widget, 0, left);
    if (!pdf_is_indirect(ctx, top) || !seen || !pdf_mark_bits_set(ctx, seen, top))
        gp_check_field(ctx, top, 0, left);
}

/* Every field the form lists, and every widget on a page, listed or not. */
static void gp_check_form(fz_context *ctx, pdf_document *pdf)
{
    pdf_mark_bits *seen = pdf_new_mark_bits(ctx, pdf);
    int left = GP_MOST_FIELDS;
    fz_try(ctx)
    {
        pdf_obj *fields = pdf_dict_getp(ctx, pdf_trailer(ctx, pdf), "Root/AcroForm/Fields");
        int n = pdf_array_len(ctx, fields);
        for (int i = 0; i < n; i++)
            gp_check_family(ctx, pdf_array_get(ctx, fields, i), seen, &left);
        int pages = pdf_count_pages(ctx, pdf);
        for (int p = 0; p < pages; p++) {
            pdf_obj *annots = pdf_dict_get(ctx, pdf_lookup_page_obj(ctx, pdf, p), PDF_NAME(Annots));
            int count = pdf_array_len(ctx, annots);
            for (int i = 0; i < count; i++) {
                pdf_obj *annot = pdf_array_get(ctx, annots, i);
                if (pdf_name_eq(ctx, pdf_dict_get(ctx, annot, PDF_NAME(Subtype)), PDF_NAME(Widget)))
                    gp_check_family(ctx, annot, seen, &left);
            }
        }
    }
    fz_always(ctx)
        pdf_drop_mark_bits(ctx, seen);
    fz_catch(ctx)
        fz_rethrow(ctx);
}

/* When MuPDF meets a damaged object it rebuilds the document from the file's
 * own bytes, and every edit made so far is gone. So look at each object before
 * the first edit, and have that happen now. */
static void gp_settle(fz_context *ctx, pdf_document *pdf)
{
    int n = pdf_xref_len(ctx, pdf);
    for (int i = 1; i < n && !pdf->repair_attempted; i++) {
        fz_try(ctx)
        {
            pdf_xref_entry *entry = pdf_get_xref_entry_no_null(ctx, pdf, i);
            if (entry->type == 'n' || entry->type == 'o')
                pdf_drop_obj(ctx, pdf_load_object(ctx, pdf, i));
        }
        fz_catch(ctx)
        {
            fz_rethrow_if(ctx, FZ_ERROR_SYSTEM);
            fz_ignore_error(ctx);
        }
    }
}

/* Copy every page of another PDF onto the end. Returns how many, or -1. */
int gp_append(gp_doc *d, const char *path, const unsigned char *data, size_t len, char *err,
              size_t errlen)
{
    pdf_document *other = NULL;
    pdf_graft_map *map = NULL;
    int added = -1;
    fz_var(other);
    fz_var(map);
    fz_var(added);
    fz_buffer *buffer = NULL;
    fz_stream *stream = NULL;
    fz_var(buffer);
    fz_var(stream);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        if (data) {
            d->limit += len;
            buffer = fz_new_buffer_from_copied_data(d->ctx, data, len);
            stream = fz_open_buffer(d->ctx, buffer);
            other = pdf_open_document_with_stream(d->ctx, stream);
        } else {
            other = pdf_open_document(d->ctx, path);
        }
        if (pdf_needs_password(d->ctx, other))
            fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "the file to merge is password-protected");
        gp_settle(d->ctx, other);
        /* Form fields cannot move between files: keep what they show. */
        pdf_bake_document(d->ctx, other, 0, 1);
        map = pdf_new_graft_map(d->ctx, pdf);
        int n = pdf_count_pages(d->ctx, other);
        for (int i = 0; i < n; i++) {
            pdf_graft_mapped_page(d->ctx, map, -1, other, i);
            gp_copy_marks(d->ctx, map, pdf, pdf_count_pages(d->ctx, pdf) - 1, other, i);
        }
        added = n;
    }
    fz_always(d->ctx)
    {
        pdf_drop_graft_map(d->ctx, map);
        pdf_drop_document(d->ctx, other);
        fz_drop_stream(d->ctx, stream);
        fz_drop_buffer(d->ctx, buffer);
    }
    fz_catch(d->ctx)
    {
        added = -1;
        gp_error(err, errlen, fz_caught_message(d->ctx));
    }
    return added;
}

/* pdf_rearrange_pages writes a new catalogue with little more than the pages,
 * outline and named destinations in it. What follows puts the rest back, without
 * anything that would keep a removed page's content in the file. */

/* Entries that do not point at pages. */
static const char *const gp_carried[] = {
    "Metadata", "Lang", "ViewerPreferences", "PageMode", "PageLayout", "OutputIntents",
    "Version",  "AF",   "Extensions",        "URI",
};
#define GP_CARRIED ((int)(sizeof gp_carried / sizeof *gp_carried))

/* Drop the widgets that are on no kept page, and fields left without any. */
static void gp_prune_fields(fz_context *ctx, pdf_obj *list, pdf_mark_bits *kept,
                            pdf_mark_bits *dropped, int depth)
{
    for (int i = pdf_array_len(ctx, list) - 1; i >= 0 && depth < 64; i--) {
        pdf_obj *field = pdf_array_get(ctx, list, i);
        pdf_obj *kids = pdf_dict_get(ctx, field, PDF_NAME(Kids));
        int gone = 0;
        if (pdf_array_len(ctx, kids) > 0) {
            gp_prune_fields(ctx, kids, kept, dropped, depth + 1);
            gone = pdf_array_len(ctx, kids) == 0;
        } else if (pdf_is_indirect(ctx, field)
                   && (pdf_dict_get(ctx, field, PDF_NAME(Rect))
                       || pdf_name_eq(ctx, pdf_dict_get(ctx, field, PDF_NAME(Subtype)),
                                      PDF_NAME(Widget)))) {
            gone = !pdf_mark_bits_set(ctx, kept, field);
        }
        if (gone) {
            if (pdf_is_indirect(ctx, field))
                pdf_mark_bits_set(ctx, dropped, field);
            pdf_array_delete(ctx, list, i);
        }
    }
}

typedef struct {
    int from;       /* the first page of a run of labels */
    pdf_obj *label; /* and how they go */
} gp_run;

static void gp_runs(fz_context *ctx, pdf_obj *node, gp_run *runs, int *n, int most, int depth)
{
    pdf_obj *nums = pdf_dict_get(ctx, node, PDF_NAME(Nums));
    int len = pdf_array_len(ctx, nums);
    for (int i = 0; i + 1 < len && *n < most; i += 2) {
        runs[*n].from = pdf_to_int(ctx, pdf_array_get(ctx, nums, i));
        runs[*n].label = pdf_array_get(ctx, nums, i + 1);
        (*n)++;
    }
    pdf_obj *kids = pdf_dict_get(ctx, node, PDF_NAME(Kids));
    for (int i = 0; depth < 8 && i < pdf_array_len(ctx, kids) && *n < most; i++)
        gp_runs(ctx, pdf_array_get(ctx, kids, i), runs, n, most, depth + 1);
}

/* Give every page the label it had: `pages[i]` is where page `i` came from. */
static void gp_relabel(fz_context *ctx, pdf_document *pdf, pdf_obj *old, const int *pages, int n)
{
    enum { MOST = 4096 };
    gp_run *runs = NULL;
    pdf_obj *tree = NULL;
    fz_var(runs);
    fz_var(tree);
    fz_try(ctx)
    {
        runs = fz_malloc_array(ctx, MOST, gp_run);
        int count = 0;
        gp_runs(ctx, old, runs, &count, MOST, 0);
        tree = pdf_new_dict(ctx, pdf, 1);
        pdf_obj *nums = pdf_dict_put_array(ctx, tree, PDF_NAME(Nums), 8);
        int before = -1;
        for (int i = 0; i < n && count > 0; i++) {
            int run = -1;
            for (int k = 0; k < count; k++)
                if (runs[k].from <= pages[i] && (run < 0 || runs[k].from > runs[run].from))
                    run = k;
            int carries_on = i > 0 && run == before && pages[i] == pages[i - 1] + 1;
            before = run;
            if (carries_on)
                continue;
            pdf_obj *label = pdf_new_dict(ctx, pdf, 3);
            pdf_array_push_int(ctx, nums, i);
            pdf_array_push_drop(ctx, nums, label);
            if (run < 0)
                continue;
            pdf_obj *was = runs[run].label;
            pdf_obj *style = pdf_dict_get(ctx, was, PDF_NAME(S));
            pdf_obj *prefix = pdf_dict_get(ctx, was, PDF_NAME(P));
            if (prefix)
                pdf_dict_put(ctx, label, PDF_NAME(P), prefix);
            if (style) {
                int first = pdf_dict_get_int(ctx, was, PDF_NAME(St));
                pdf_dict_put(ctx, label, PDF_NAME(S), style);
                pdf_dict_put_int(ctx, label, PDF_NAME(St),
                                 (int64_t)(first > 0 ? first : 1) + pages[i] - runs[run].from);
            }
        }
        if (count > 0)
            pdf_dict_puts(ctx, pdf_dict_get(ctx, pdf_trailer(ctx, pdf), PDF_NAME(Root)),
                          "PageLabels", tree);
    }
    fz_always(ctx)
    {
        fz_free(ctx, runs);
        pdf_drop_obj(ctx, tree);
    }
    fz_catch(ctx)
        fz_rethrow(ctx);
}

static int gp_by_value(const void *a, const void *b)
{
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

/* A button on a kept page that jumps to a removed one, or a reply to a note on
 * it, would keep it all in the file. Empty the removed pages and their marks:
 * whatever still points at them finds nothing. */
static void gp_erase(fz_context *ctx, pdf_document *pdf, pdf_obj **old, int count,
                     const int *numbers, int n, pdf_mark_bits *kept)
{
    for (int p = 0; p < count; p++) {
        int num = pdf_to_num(ctx, old[p]);
        if (!num || bsearch(&num, numbers, n, sizeof *numbers, gp_by_value))
            continue;
        pdf_obj *annots = pdf_dict_get(ctx, old[p], PDF_NAME(Annots));
        for (int i = 0; i < pdf_array_len(ctx, annots); i++) {
            pdf_obj *annot = pdf_array_get(ctx, annots, i);
            /* Asking marks it, so one on two removed pages goes once. */
            if (pdf_is_indirect(ctx, annot) && !pdf_mark_bits_set(ctx, kept, annot))
                pdf_delete_object(ctx, pdf, pdf_to_num(ctx, annot));
        }
        pdf_delete_object(ctx, pdf, num);
    }
}

static void gp_rearrange(fz_context *ctx, pdf_document *pdf, const int *pages, int n)
{
    pdf_obj *carried[GP_CARRIED] = { NULL };
    pdf_obj *form = NULL, *labels = NULL, *dests = NULL, *files = NULL, *scripts = NULL;
    pdf_mark_bits *kept = NULL, *dropped = NULL;
    int *numbers = NULL; /* of the kept page objects, in order */
    pdf_obj **old = NULL; /* every page as it was */
    int count = 0;
    fz_var(numbers);
    fz_var(old);
    fz_var(count);
    fz_var(form);
    fz_var(labels);
    fz_var(dests);
    fz_var(files);
    fz_var(scripts);
    fz_var(kept);
    fz_var(dropped);
    fz_try(ctx)
    {
        pdf_obj *root = pdf_dict_get(ctx, pdf_trailer(ctx, pdf), PDF_NAME(Root));
        for (int i = 0; i < GP_CARRIED; i++)
            carried[i] = pdf_keep_obj(ctx, pdf_dict_gets(ctx, root, gp_carried[i]));
        form = pdf_keep_obj(ctx, pdf_dict_get(ctx, root, PDF_NAME(AcroForm)));
        labels = pdf_keep_obj(ctx, pdf_dict_gets(ctx, root, "PageLabels"));
        dests = pdf_keep_obj(ctx, pdf_dict_get(ctx, root, PDF_NAME(Dests)));
        files = pdf_keep_obj(ctx, pdf_dict_getp(ctx, root, "Names/EmbeddedFiles"));
        scripts = pdf_keep_obj(ctx, pdf_dict_getp(ctx, root, "Names/JavaScript"));

        int all = pdf_count_pages(ctx, pdf);
        old = fz_malloc_array(ctx, all, pdf_obj *);
        for (; count < all; count++)
            old[count] = pdf_keep_obj(ctx, pdf_lookup_page_obj(ctx, pdf, count));

        pdf_rearrange_pages(ctx, pdf, n, pages, PDF_CLEAN_STRUCTURE_DROP);

        root = pdf_dict_get(ctx, pdf_trailer(ctx, pdf), PDF_NAME(Root));
        for (int i = 0; i < GP_CARRIED; i++)
            if (carried[i])
                pdf_dict_puts(ctx, root, gp_carried[i], carried[i]);
        if (files || scripts) {
            pdf_obj *names = pdf_dict_get(ctx, root, PDF_NAME(Names));
            if (!names)
                names = pdf_dict_put_dict(ctx, root, PDF_NAME(Names), 2);
            if (files)
                pdf_dict_puts(ctx, names, "EmbeddedFiles", files);
            if (scripts)
                pdf_dict_puts(ctx, names, "JavaScript", scripts);
        }

        kept = pdf_new_mark_bits(ctx, pdf);
        dropped = pdf_new_mark_bits(ctx, pdf);
        for (int p = 0; p < n; p++) {
            pdf_obj *page = pdf_lookup_page_obj(ctx, pdf, p);
            pdf_mark_bits_set(ctx, kept, page);
            pdf_obj *annots = pdf_dict_get(ctx, page, PDF_NAME(Annots));
            for (int i = 0; i < pdf_array_len(ctx, annots); i++) {
                pdf_obj *annot = pdf_array_get(ctx, annots, i);
                if (pdf_is_indirect(ctx, annot))
                    pdf_mark_bits_set(ctx, kept, annot);
            }
        }
        numbers = fz_malloc_array(ctx, n, int);
        for (int p = 0; p < n; p++)
            numbers[p] = pdf_to_num(ctx, pdf_lookup_page_obj(ctx, pdf, p));
        qsort(numbers, n, sizeof *numbers, gp_by_value);
        /* Old-style named destinations: those that lead to a kept page. */
        for (int i = pdf_dict_len(ctx, dests) - 1; i >= 0; i--) {
            pdf_obj *to = pdf_dict_get_val(ctx, dests, i);
            if (pdf_is_dict(ctx, to))
                to = pdf_dict_get(ctx, to, PDF_NAME(D));
            int page = pdf_to_num(ctx, pdf_array_get(ctx, to, 0));
            if (!bsearch(&page, numbers, n, sizeof *numbers, gp_by_value))
                pdf_dict_del(ctx, dests, pdf_dict_get_key(ctx, dests, i));
        }
        if (dests)
            pdf_dict_put(ctx, root, PDF_NAME(Dests), dests);
        if (form) {
            pdf_obj *fields = pdf_dict_get(ctx, form, PDF_NAME(Fields));
            gp_prune_fields(ctx, fields, kept, dropped, 0);
            pdf_obj *order = pdf_dict_gets(ctx, form, "CO");
            for (int i = pdf_array_len(ctx, order) - 1; i >= 0; i--) {
                pdf_obj *field = pdf_array_get(ctx, order, i);
                if (pdf_is_indirect(ctx, field) && pdf_mark_bits_set(ctx, dropped, field))
                    pdf_array_delete(ctx, order, i);
            }
            /* An XFA form describes pages that may be gone, with their values. */
            pdf_dict_dels(ctx, form, "XFA");
            pdf_dict_put(ctx, root, PDF_NAME(AcroForm), form);
        }
        if (labels)
            gp_relabel(ctx, pdf, labels, pages, n);
        gp_erase(ctx, pdf, old, count, numbers, n, kept);
    }
    fz_always(ctx)
    {
        for (int i = 0; i < GP_CARRIED; i++)
            pdf_drop_obj(ctx, carried[i]);
        pdf_drop_obj(ctx, form);
        pdf_drop_obj(ctx, labels);
        pdf_drop_obj(ctx, dests);
        pdf_drop_obj(ctx, files);
        pdf_drop_obj(ctx, scripts);
        fz_free(ctx, numbers);
        for (int i = 0; i < count; i++)
            pdf_drop_obj(ctx, old[i]);
        fz_free(ctx, old);
        pdf_drop_mark_bits(ctx, kept);
        pdf_drop_mark_bits(ctx, dropped);
    }
    fz_catch(ctx)
        fz_rethrow(ctx);
}

/* Keep only the listed pages, in that order, each turned by `turns` quarters. */
int gp_arrange(gp_doc *d, const int *pages, const unsigned char *turns, int n, char *err,
               size_t errlen)
{
    int ok = 0;
    fz_var(ok);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        gp_check_form(d->ctx, pdf);
        gp_rearrange(d->ctx, pdf, pages, n);
        for (int i = 0; i < n; i++) {
            if (!turns[i])
                continue;
            pdf_obj *page = pdf_lookup_page_obj(d->ctx, pdf, i);
            int was = pdf_to_int(d->ctx, pdf_dict_get_inheritable(d->ctx, page, PDF_NAME(Rotate)));
            pdf_dict_put_int(d->ctx, page, PDF_NAME(Rotate), (was % 360 + 90 * turns[i]) % 360);
        }
        ok = 1;
    }
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}

/* Write the whole document anew, so removed pages are really gone. */
/* Before editing. Fails if the repaired file has other pages than the one shown. */
int gp_ready(gp_doc *d, char *err, size_t errlen)
{
    int ok = 0;
    fz_var(ok);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        int pages = pdf_count_pages(d->ctx, pdf);
        gp_settle(d->ctx, pdf);
        if (pdf_count_pages(d->ctx, pdf) != pages)
            fz_throw(d->ctx, FZ_ERROR_FORMAT, "the file is too damaged to edit");
        ok = 1;
    }
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}

int gp_save(gp_doc *d, const char *path, char *err, size_t errlen)
{
    int ok = 0;
    fz_var(ok);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        pdf_write_options options = pdf_default_write_options;
        options.do_garbage = 3;
        options.do_compress = 1;
        options.do_compress_images = 1;
        options.do_compress_fonts = 1;
        int repaired = pdf->repair_attempted;
        pdf_save_document(d->ctx, pdf, path, &options);
        /* A repair this late has lost the edits: see gp_settle. */
        if (pdf->repair_attempted != repaired)
            fz_throw(d->ctx, FZ_ERROR_FORMAT, "the file is damaged, and the edits were not saved");
        ok = 1;
    }
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}

/* For the tests: the same file as gp_save, but with its streams left legible. */
int gp_save_readable(gp_doc *d, const char *path)
{
    int ok = 0;
    fz_var(ok);
    fz_try(d->ctx)
    {
        pdf_write_options options = pdf_default_write_options;
        options.do_garbage = 3;
        pdf_save_document(d->ctx, gp_pdf(d), path, &options);
        ok = 1;
    }
    fz_catch(d->ctx) ok = 0;
    return ok;
}

/* ---- marks (annotations) ---- */

/* Kinds, as the Rust side numbers them. */
enum { GP_HIGHLIGHT, GP_UNDERLINE, GP_STRIKE, GP_NOTE, GP_DRAWING, GP_OTHER, GP_TYPED,
       GP_PICTURE };

typedef void (*gp_mark_cb)(void *user, int kind, float x0, float y0, float x1, float y1,
                           const float *rgb, const char *text, const char *excerpt, float size);

static int gp_kind(enum pdf_annot_type type)
{
    switch (type) {
    case PDF_ANNOT_HIGHLIGHT: return GP_HIGHLIGHT;
    case PDF_ANNOT_UNDERLINE: return GP_UNDERLINE;
    case PDF_ANNOT_STRIKE_OUT: return GP_STRIKE;
    case PDF_ANNOT_TEXT: return GP_NOTE;
    case PDF_ANNOT_INK: return GP_DRAWING;
    case PDF_ANNOT_FREE_TEXT: return GP_TYPED;
    case PDF_ANNOT_STAMP: return GP_PICTURE;
    default: return GP_OTHER;
    }
}

/* Cheap test, so that listing a long book does not load every page. */
int gp_has_marks(gp_doc *d, int number)
{
    int has = 0;
    fz_var(has);
    fz_try(d->ctx)
    {
        pdf_document *pdf = pdf_specifics(d->ctx, d->doc);
        if (pdf) {
            pdf_obj *page = pdf_lookup_page_obj(d->ctx, pdf, number);
            has = pdf_array_len(d->ctx, pdf_dict_get(d->ctx, page, PDF_NAME(Annots))) > 0;
        }
    }
    fz_catch(d->ctx) has = 0;
    return has;
}

/* Each mark of a page: `mark` once, then `box` for each of its text boxes. */
void gp_marks(gp_doc *d, int number, gp_mark_cb mark, gp_rect_cb box, void *user)
{
    pdf_page *page = NULL;
    fz_stext_page *stext = NULL;
    char *excerpt = NULL;
    fz_var(page);
    fz_var(stext);
    fz_var(excerpt);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        page = pdf_load_page(d->ctx, pdf, number);
        fz_rect o = fz_bound_page(d->ctx, &page->super);
        for (pdf_annot *a = pdf_first_annot(d->ctx, page); a; a = pdf_next_annot(d->ctx, a)) {
            int kind = gp_kind(pdf_annot_type(d->ctx, a));
            fz_rect r = pdf_bound_annot(d->ctx, a);
            float color[4] = { 0, 0, 0, 0 }, rgb[3] = { 0.5f, 0.5f, 0.5f };
            int n = 0;
            float size = 0;
            /* A text box keeps its colour with its type, not as a background. */
            if (kind == GP_TYPED) {
                const char *font = NULL;
                pdf_annot_default_appearance(d->ctx, a, &font, &size, &n, color);
            } else {
                pdf_annot_color(d->ctx, a, &n, color);
            }
            for (int i = 0; i < 3; i++)
                if (n == 3 || n == 1)
                    rgb[i] = color[n == 3 ? i : 0];
            int quads = kind <= GP_STRIKE ? pdf_annot_quad_point_count(d->ctx, a) : 0;
            if (quads > 0) {
                if (!stext)
                    stext = fz_new_stext_page_from_page(d->ctx, &page->super, NULL);
                fz_rect first = fz_rect_from_quad(pdf_annot_quad_point(d->ctx, a, 0));
                fz_rect last = fz_rect_from_quad(pdf_annot_quad_point(d->ctx, a, quads - 1));
                excerpt = fz_copy_selection(
                    d->ctx, stext, fz_make_point(first.x0, (first.y0 + first.y1) / 2),
                    fz_make_point(last.x1, (last.y0 + last.y1) / 2), 0);
            }
            mark(user, kind, r.x0 - o.x0, r.y0 - o.y0, r.x1 - o.x0, r.y1 - o.y0, rgb,
                 pdf_annot_contents(d->ctx, a), excerpt ? excerpt : "", size);
            for (int i = 0; i < quads; i++) {
                fz_quad q = pdf_annot_quad_point(d->ctx, a, i);
                gp_quads(&q, 1, o, box, user);
            }
            fz_free(d->ctx, excerpt);
            excerpt = NULL;
        }
    }
    fz_always(d->ctx)
    {
        fz_free(d->ctx, excerpt);
        fz_drop_stext_page(d->ctx, stext);
        fz_drop_page(d->ctx, (fz_page *)page);
    }
    fz_catch(d->ctx) {}
}

/* Text boxes use Helvetica, which every reader has. */
static void gp_typeface(fz_context *ctx, pdf_annot *a, float size, const float *rgb)
{
    pdf_set_annot_default_appearance(ctx, a, "Helv", size, 3, rgb);
}

/* `data` holds `n` boxes (x0 y0 x1 y1) for text marks, one point for a note, `n`
 * points (x y) of a stroke, a box and a type size for a text box, or a box for a
 * picture whose PNG is `image`. */
int gp_add_mark(gp_doc *d, int number, int kind, const float *rgb, const float *data, int n,
                const char *text, const unsigned char *image, size_t image_len, char *err,
                size_t errlen)
{
    pdf_page *page = NULL;
    pdf_annot *a = NULL;
    fz_quad *quads = NULL;
    fz_point *points = NULL;
    fz_buffer *buffer = NULL;
    fz_image *picture = NULL;
    int ok = 0;
    fz_var(page);
    fz_var(a);
    fz_var(quads);
    fz_var(points);
    fz_var(buffer);
    fz_var(picture);
    fz_var(ok);
    fz_try(d->ctx)
    {
        static const enum pdf_annot_type types[] = {
            PDF_ANNOT_HIGHLIGHT, PDF_ANNOT_UNDERLINE, PDF_ANNOT_STRIKE_OUT, PDF_ANNOT_TEXT,
            PDF_ANNOT_INK, PDF_ANNOT_UNKNOWN, PDF_ANNOT_FREE_TEXT, PDF_ANNOT_STAMP
        };
        if (kind < GP_HIGHLIGHT || kind > GP_PICTURE || kind == GP_OTHER || n < 1)
            fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "not a mark");
        pdf_document *pdf = gp_pdf(d);
        page = pdf_load_page(d->ctx, pdf, number);
        fz_rect o = fz_bound_page(d->ctx, &page->super);
        a = pdf_create_annot(d->ctx, page, types[kind]);
        if (kind <= GP_STRIKE) {
            quads = fz_malloc_array(d->ctx, n, fz_quad);
            for (int i = 0; i < n; i++) {
                const float *b = data + 4 * i;
                quads[i] = fz_quad_from_rect(
                    fz_make_rect(b[0] + o.x0, b[1] + o.y0, b[2] + o.x0, b[3] + o.y0));
            }
            pdf_set_annot_quad_points(d->ctx, a, n, quads);
        } else if (kind == GP_NOTE) {
            float x = data[0] + o.x0, y = data[1] + o.y0;
            pdf_set_annot_rect(d->ctx, a, fz_make_rect(x, y, x + 20, y + 20));
        } else if (kind == GP_DRAWING) {
            points = fz_malloc_array(d->ctx, n, fz_point);
            for (int i = 0; i < n; i++)
                points[i] = fz_make_point(data[2 * i] + o.x0, data[2 * i + 1] + o.y0);
            pdf_set_annot_ink_list(d->ctx, a, 1, &n, points);
            pdf_set_annot_border_width(d->ctx, a, 2);
        } else {
            fz_rect box = fz_make_rect(data[0] + o.x0, data[1] + o.y0, data[2] + o.x0,
                                       data[3] + o.y0);
            if (kind == GP_PICTURE) {
                buffer = fz_new_buffer_from_copied_data(d->ctx, image, image_len);
                picture = fz_new_image_from_buffer(d->ctx, buffer);
                pdf_set_annot_rect(d->ctx, a, box);
                pdf_set_annot_stamp_image(d->ctx, a, picture);
                pdf_set_annot_rect(d->ctx, a, box);
            } else {
                pdf_set_annot_rect(d->ctx, a, box);
                pdf_set_annot_border_width(d->ctx, a, 0);
                gp_typeface(d->ctx, a, data[4], rgb);
            }
        }
        if (kind < GP_TYPED)
            pdf_set_annot_color(d->ctx, a, 3, rgb);
        if (text[0])
            pdf_set_annot_contents(d->ctx, a, text);
        pdf_update_annot(d->ctx, a);
        if (kind == GP_PICTURE) {
            /* MuPDF draws the picture in the page's own directions; turn it
             * against the page's rotation so it appears upright. */
            pdf_obj *obj = pdf_annot_obj(d->ctx, a);
            pdf_obj *page_obj = pdf_lookup_page_obj(d->ctx, pdf, number);
            int turn = pdf_to_int(d->ctx,
                                  pdf_dict_get_inheritable(d->ctx, page_obj, PDF_NAME(Rotate)));
            pdf_obj *ap = pdf_dict_getl(d->ctx, obj, PDF_NAME(AP), PDF_NAME(N), NULL);
            if (ap && turn % 360)
                pdf_dict_put_matrix(d->ctx, ap, PDF_NAME(Matrix), fz_rotate((float)turn));
        }
        ok = 1;
    }
    fz_always(d->ctx)
    {
        fz_free(d->ctx, quads);
        fz_free(d->ctx, points);
        fz_drop_image(d->ctx, picture);
        fz_drop_buffer(d->ctx, buffer);
        pdf_drop_annot(d->ctx, a);
        fz_drop_page(d->ctx, (fz_page *)page);
    }
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}

/* A removed mark's text leaves the file only if nothing points at it any more:
 * its popup goes too, and replies to it stand on their own. */
static void gp_remove_mark(fz_context *ctx, pdf_page *page, pdf_annot *a)
{
    int gone = pdf_to_num(ctx, pdf_annot_obj(ctx, a));
    pdf_delete_annot(ctx, page, a);
    pdf_obj *annots = pdf_dict_get(ctx, page->obj, PDF_NAME(Annots));
    for (int i = pdf_array_len(ctx, annots) - 1; i >= 0 && gone; i--) {
        pdf_obj *other = pdf_array_get(ctx, annots, i);
        if (pdf_to_num(ctx, pdf_dict_get(ctx, other, PDF_NAME(Parent))) == gone
            && pdf_name_eq(ctx, pdf_dict_get(ctx, other, PDF_NAME(Subtype)), PDF_NAME(Popup))) {
            pdf_array_delete(ctx, annots, i);
        } else if (pdf_to_num(ctx, pdf_dict_get(ctx, other, PDF_NAME(IRT))) == gone) {
            pdf_dict_del(ctx, other, PDF_NAME(IRT));
            pdf_dict_dels(ctx, other, "RT");
        }
    }
}

/* `what`: 0 remove, 1 recolour, 2 replace the text, 3 move to the box in `data`,
 * 4 set the type size to data[0]. */
int gp_change_mark(gp_doc *d, int number, int index, int what, const float *rgb,
                   const float *data, const char *text, char *err, size_t errlen)
{
    pdf_page *page = NULL;
    int ok = 0;
    fz_var(page);
    fz_var(ok);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        page = pdf_load_page(d->ctx, pdf, number);
        pdf_annot *a = pdf_first_annot(d->ctx, page);
        for (int i = 0; a && i < index; i++)
            a = pdf_next_annot(d->ctx, a);
        if (!a)
            fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "no such mark");
        if (what == 0) {
            gp_remove_mark(d->ctx, page, a);
        } else if (what == 3) {
            /* The picture or text scales with the box; do not redraw it. */
            fz_rect o = fz_bound_page(d->ctx, &page->super);
            fz_rect box = fz_make_rect(data[0] + o.x0, data[1] + o.y0, data[2] + o.x0,
                                       data[3] + o.y0);
            pdf_set_annot_rect(d->ctx, a, box);
            if (pdf_annot_type(d->ctx, a) == PDF_ANNOT_FREE_TEXT)
                pdf_update_annot(d->ctx, a);
        } else {
            int typed = pdf_annot_type(d->ctx, a) == PDF_ANNOT_FREE_TEXT;
            const char *font = NULL;
            float size = 12, color[4] = { 0, 0, 0, 0 };
            int n = 0;
            if (typed)
                pdf_annot_default_appearance(d->ctx, a, &font, &size, &n, color);
            if (what == 1 && typed)
                gp_typeface(d->ctx, a, size, rgb);
            else if (what == 1)
                pdf_set_annot_color(d->ctx, a, 3, rgb);
            else if (what == 4 && typed)
                gp_typeface(d->ctx, a, data[0], n == 3 ? color : rgb);
            else if (what == 2)
                pdf_set_annot_contents(d->ctx, a, text);
            pdf_update_annot(d->ctx, a);
        }
        ok = 1;
    }
    fz_always(d->ctx) fz_drop_page(d->ctx, (fz_page *)page);
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}

/* The page's quarter turns plus `turn`; returns what the page had, so that it
 * can be put back with gp_set_rotation. Returns -1 on failure. */
int gp_turn_page(gp_doc *d, int number, int turn)
{
    int was = -1;
    fz_var(was);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        pdf_obj *page = pdf_lookup_page_obj(d->ctx, pdf, number);
        was = pdf_to_int(d->ctx, pdf_dict_get_inheritable(d->ctx, page, PDF_NAME(Rotate)));
        was = ((was % 360) + 360) % 360;
        pdf_dict_put_int(d->ctx, page, PDF_NAME(Rotate), (was + 90 * turn) % 360);
    }
    fz_catch(d->ctx) was = -1;
    return was;
}

void gp_set_rotation(gp_doc *d, int number, int degrees)
{
    fz_try(d->ctx)
    {
        pdf_obj *page = pdf_lookup_page_obj(d->ctx, gp_pdf(d), number);
        pdf_dict_put_int(d->ctx, page, PDF_NAME(Rotate), degrees);
    }
    fz_catch(d->ctx) {}
}

/* ---- form fields ---- */

typedef void (*gp_field_cb)(void *user, int kind, float x0, float y0, float x1, float y1,
                            const char *value, int locked);

/* The length of the array at `path` from the trailer, 1 for anything else that
 * is there, and 0 for nothing. */
int gp_entry(gp_doc *d, const char *path)
{
    int n = 0;
    fz_var(n);
    fz_try(d->ctx)
    {
        pdf_document *pdf = gp_pdf(d);
        pdf_obj *obj = pdf_dict_getp(d->ctx, pdf_trailer(d->ctx, pdf), path);
        n = pdf_is_array(d->ctx, obj) ? pdf_array_len(d->ctx, obj) : obj != NULL;
    }
    fz_catch(d->ctx) n = 0;
    return n;
}

void gp_page_label(gp_doc *d, int number, gp_text_cb text, void *user)
{
    char label[64];
    fz_try(d->ctx)
    {
        pdf_page_label(d->ctx, gp_pdf(d), number, label, sizeof label);
        text(user, label);
    }
    fz_catch(d->ctx) {}
}

int gp_has_form(gp_doc *d)
{
    int has = 0;
    fz_var(has);
    fz_try(d->ctx)
    {
        pdf_document *pdf = pdf_specifics(d->ctx, d->doc);
        if (pdf) {
            pdf_obj *fields = pdf_dict_getp(d->ctx, pdf_trailer(d->ctx, pdf), "Root/AcroForm/Fields");
            has = pdf_array_len(d->ctx, fields) > 0;
        }
    }
    fz_catch(d->ctx) has = 0;
    return has;
}

/* Kinds: 0 text, 1 several lines, 2 tick box or radio, 3 list, 4 other. Each
 * field is followed by `option` for each entry of its list. */
void gp_fields(gp_doc *d, int number, gp_field_cb field, gp_text_cb option, void *user)
{
    pdf_page *page = NULL;
    const char **options = NULL;
    fz_var(page);
    fz_var(options);
    fz_try(d->ctx)
    {
        page = pdf_load_page(d->ctx, gp_pdf(d), number);
        fz_rect o = fz_bound_page(d->ctx, &page->super);
        for (pdf_annot *w = pdf_first_widget(d->ctx, page); w; w = pdf_next_widget(d->ctx, w)) {
            enum pdf_widget_type type = pdf_widget_type(d->ctx, w);
            int flags = pdf_annot_field_flags(d->ctx, w);
            int kind = 4;
            if (type == PDF_WIDGET_TYPE_TEXT)
                kind = (flags & PDF_TX_FIELD_IS_MULTILINE) ? 1 : 0;
            else if (type == PDF_WIDGET_TYPE_CHECKBOX || type == PDF_WIDGET_TYPE_RADIOBUTTON)
                kind = 2;
            else if (type == PDF_WIDGET_TYPE_COMBOBOX || type == PDF_WIDGET_TYPE_LISTBOX)
                kind = 3;
            fz_rect r = pdf_bound_widget(d->ctx, w);
            field(user, kind, r.x0 - o.x0, r.y0 - o.y0, r.x1 - o.x0, r.y1 - o.y0,
                  pdf_annot_field_value(d->ctx, w), (flags & PDF_FIELD_IS_READ_ONLY) != 0);
            if (kind == 3) {
                int n = pdf_choice_widget_options(d->ctx, w, 0, NULL);
                if (n > 0 && n <= 2000) {
                    options = fz_malloc_array(d->ctx, n, const char *);
                    pdf_choice_widget_options(d->ctx, w, 0, options);
                    for (int i = 0; i < n; i++)
                        option(user, options[i]);
                    fz_free(d->ctx, options);
                    options = NULL;
                }
            }
        }
    }
    fz_always(d->ctx)
    {
        fz_free(d->ctx, options);
        fz_drop_page(d->ctx, (fz_page *)page);
    }
    fz_catch(d->ctx) {}
}

/* Type or choose `value`, or with a null value press the tick box or button. */
int gp_fill(gp_doc *d, int number, int index, const char *value, char *err, size_t errlen)
{
    pdf_page *page = NULL;
    int ok = 0;
    fz_var(page);
    fz_var(ok);
    fz_try(d->ctx)
    {
        page = pdf_load_page(d->ctx, gp_pdf(d), number);
        pdf_annot *w = pdf_first_widget(d->ctx, page);
        for (int i = 0; w && i < index; i++)
            w = pdf_next_widget(d->ctx, w);
        if (!w)
            fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "no such field");
        int left = GP_MOST_FIELDS;
        gp_check_family(d->ctx, pdf_annot_obj(d->ctx, w), NULL, &left);
        enum pdf_widget_type type = pdf_widget_type(d->ctx, w);
        if (!value)
            pdf_toggle_widget(d->ctx, w);
        else if (type == PDF_WIDGET_TYPE_COMBOBOX || type == PDF_WIDGET_TYPE_LISTBOX)
            pdf_set_choice_field_value(d->ctx, w, value);
        else if (!pdf_set_text_field_value(d->ctx, w, value))
            fz_throw(d->ctx, FZ_ERROR_ARGUMENT, "the form does not accept that value");
        pdf_update_page(d->ctx, page);
        ok = 1;
    }
    fz_always(d->ctx) fz_drop_page(d->ctx, (fz_page *)page);
    fz_catch(d->ctx) gp_error(err, errlen, fz_caught_message(d->ctx));
    return ok;
}
