/* webkittextfix: GStreamer tracer that works around a WebKitGTK playback stall.
 *
 * WebKit's WebKitTextCombiner only links its webvttenc encoder when the first
 * subtitle *buffer* reaches a combiner pad (webkitTextCombinerPadChain). Until
 * then the ghost pad has no target and every GAP event is dropped, so the text
 * appsink never prerolls. If the first cue is beyond the demuxer's read-ahead
 * window, the pipeline never reaches PAUSED and the <video> spins forever.
 *
 * This tracer watches for WebKitTextCombiner elements and, on the CAPS event of
 * each combiner sink pad, performs the same encoder setup WebKit would do on
 * the first buffer. WebKit's own lazy setup later sees the webvttenc target and
 * leaves the pipeline alone ("pipeline is already correct").
 *
 * Enable with: GST_PLUGIN_PATH=<dir> GST_TRACERS=webkittextfix
 */
#include <gst/gst.h>

#define GST_TYPE_WEBKIT_TEXT_FIX (gst_webkit_text_fix_get_type())
G_DECLARE_FINAL_TYPE(GstWebkitTextFix, gst_webkit_text_fix, GST, WEBKIT_TEXT_FIX, GstTracer)

struct _GstWebkitTextFix {
    GstTracer parent;
};

G_DEFINE_TYPE(GstWebkitTextFix, gst_webkit_text_fix, GST_TYPE_TRACER)

GST_DEBUG_CATEGORY_STATIC(webkit_text_fix_debug);
#define GST_CAT_DEFAULT webkit_text_fix_debug

static void link_encoder(GstPad *pad, GstElement *combiner)
{
    GstPad *target = gst_ghost_pad_get_target(GST_GHOST_PAD(pad));
    if (target) {
        gst_object_unref(target);
        return; /* already set up (by us or by WebKit) */
    }

    GstPad *inner = NULL;
    g_object_get(pad, "inner-combiner-pad", &inner, NULL);
    if (!inner) {
        GST_WARNING_OBJECT(pad, "no inner-combiner-pad, not touching it");
        return;
    }

    GstElement *vtt = gst_element_factory_make("webvttenc", NULL);
    if (!vtt) {
        GST_WARNING_OBJECT(pad, "webvttenc not available");
        gst_object_unref(inner);
        return;
    }

    /* Wrap webvttenc in a bin: WebKit's lazy setup (re)creates an encoder
     * whenever the ghost target's parent is a bare webvttenc, which would
     * orphan ours and drop the first cue. With a bin as the target's parent
     * WebKit treats the path as already correct. */
    GstElement *encoder = gst_bin_new(NULL);
    gst_bin_add(GST_BIN(encoder), vtt);
    GstPad *vttSink = gst_element_get_static_pad(vtt, "sink");
    GstPad *vttSrc = gst_element_get_static_pad(vtt, "src");
    gst_element_add_pad(encoder, gst_ghost_pad_new("sink", vttSink));
    gst_element_add_pad(encoder, gst_ghost_pad_new("src", vttSrc));
    gst_object_unref(vttSink);
    gst_object_unref(vttSrc);

    gst_bin_add(GST_BIN(combiner), encoder);
    gst_element_sync_state_with_parent(encoder);

    GstPad *encSink = gst_element_get_static_pad(encoder, "sink");
    GstPad *encSrc = gst_element_get_static_pad(encoder, "src");
    gst_ghost_pad_set_target(GST_GHOST_PAD(pad), encSink);
    GstPadLinkReturn ret = gst_pad_link(encSrc, inner);
    GST_INFO_OBJECT(pad, "linked webvttenc ahead of first cue (link result %d)", ret);

    gst_object_unref(encSink);
    gst_object_unref(encSrc);
    gst_object_unref(inner);
}

static GstPadProbeReturn on_combiner_pad_event(GstPad *pad, GstPadProbeInfo *info, gpointer user_data)
{
    GstEvent *event = GST_PAD_PROBE_INFO_EVENT(info);
    if (GST_EVENT_TYPE(event) != GST_EVENT_CAPS)
        return GST_PAD_PROBE_OK;

    GstCaps *caps = NULL;
    gst_event_parse_caps(event, &caps);
    GstCaps *text = gst_caps_new_empty_simple("text/x-raw");
    gboolean isText = caps && gst_caps_can_intersect(text, caps);
    gst_caps_unref(text);

    if (isText) {
        GstObject *parent = gst_pad_get_parent(pad);
        if (parent) {
            link_encoder(pad, GST_ELEMENT(parent));
            gst_object_unref(parent);
        }
    }
    /* One-shot: WebKit handles any later caps changes itself. */
    return GST_PAD_PROBE_REMOVE;
}

static void on_pad_added(GstElement *element, GstPad *pad, gpointer user_data)
{
    if (GST_PAD_DIRECTION(pad) != GST_PAD_SINK || !GST_IS_GHOST_PAD(pad))
        return;
    GST_DEBUG_OBJECT(pad, "watching WebKit text combiner pad");
    gst_pad_add_probe(pad, GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM, on_combiner_pad_event, NULL, NULL);
}

static void on_element_new(GObject *tracer, GstClockTime ts, GstElement *element)
{
    if (g_strcmp0(G_OBJECT_TYPE_NAME(element), "WebKitTextCombiner") != 0)
        return;
    GST_INFO_OBJECT(element, "attaching to WebKit text combiner");
    g_signal_connect(element, "pad-added", G_CALLBACK(on_pad_added), NULL);
}

static void gst_webkit_text_fix_class_init(GstWebkitTextFixClass *klass)
{
}

static void gst_webkit_text_fix_init(GstWebkitTextFix *self)
{
    gst_tracing_register_hook(GST_TRACER(self), "element-new", G_CALLBACK(on_element_new));
}

static gboolean plugin_init(GstPlugin *plugin)
{
    GST_DEBUG_CATEGORY_INIT(webkit_text_fix_debug, "webkittextfix", 0, "WebKit text combiner preroll fix");
    return gst_tracer_register(plugin, "webkittextfix", GST_TYPE_WEBKIT_TEXT_FIX);
}

#define PACKAGE "emby-theater"
GST_PLUGIN_DEFINE(GST_VERSION_MAJOR, GST_VERSION_MINOR, webkittextfix,
    "Links WebKit's WebVTT encoder before the first subtitle cue so playback can preroll",
    plugin_init, "1.0", "LGPL", PACKAGE, "https://github.com/hatharry/emby-theater-tauri")
