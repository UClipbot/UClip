// Disposable GTK client. The caller provides a private Wayland compositor.
#include <gtk/gtk.h>
#include <stdio.h>
#include <string.h>

static const char *mime;
static gchar *bytes;
static gsize length;
static GtkClipboard *clipboard;
static gboolean read_mode;
static gboolean sensitive;

static void send_content(GtkClipboard *cb, GtkSelectionData *data, guint info, gpointer user) {
    gtk_selection_data_set(data, gtk_selection_data_get_target(data), 8,
        (const guchar *)(info ? "secret" : bytes), info ? 6 : length);
}

static gboolean transfer(gpointer win) {
    if (!gtk_window_is_active(GTK_WINDOW(win))) return G_SOURCE_CONTINUE;
    if (read_mode) {
        GtkSelectionData *data = gtk_clipboard_wait_for_contents(clipboard, gdk_atom_intern(mime, FALSE));
        if (!data || gtk_selection_data_get_length(data) < 0) return G_SOURCE_CONTINUE;
        fwrite(gtk_selection_data_get_data(data), 1, gtk_selection_data_get_length(data), stdout);
        gtk_selection_data_free(data);
        gtk_main_quit();
    } else {
        GtkTargetEntry types[] = {{(gchar *)mime, 0, 0}, {"x-kde-passwordManagerHint", 0, 1}};
        if (!gtk_clipboard_set_with_data(clipboard, types, sensitive ? 2 : 1, send_content, NULL, NULL))
            exit(2);
        puts("ready");
        fflush(stdout);
    }
    return G_SOURCE_REMOVE;
}

static void changed(GtkEditable *editor, gpointer user) {
    puts(gtk_entry_get_text(GTK_ENTRY(editor)));
    fflush(stdout);
}

static void buffer_changed(GtkTextBuffer *buffer, gpointer user) {
    GtkTextIter start, end;
    gtk_text_buffer_get_bounds(buffer, &start, &end);
    gchar *text = gtk_text_buffer_get_text(buffer, &start, &end, FALSE);
    puts(text);
    fflush(stdout);
    g_free(text);
}

int main(int argc, char **argv) {
    gtk_init(&argc, &argv);
    if (argc < 3) return 1;
    GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(window), "UClip test client");
    if (!strcmp(argv[1], "editor")) {
        gboolean multiline = !strcmp(argv[2], "multiline");
        GtkWidget *entry = multiline ? gtk_text_view_new() : gtk_entry_new();
        gtk_container_add(GTK_CONTAINER(window), entry);
        if (multiline) {
            GtkTextBuffer *buffer = gtk_text_view_get_buffer(GTK_TEXT_VIEW(entry));
            g_signal_connect(buffer, "changed", G_CALLBACK(buffer_changed), NULL);
        } else {
            g_signal_connect(entry, "changed", G_CALLBACK(changed), NULL);
        }
        gtk_widget_show_all(window);
        gtk_widget_grab_focus(entry);
        gtk_main();
        return 0;
    }
    mime = argv[2];
    read_mode = !strcmp(argv[1], "read");
    sensitive = !strcmp(argv[1], "sensitive");
    if (!read_mode && (argc != 4 || !g_file_get_contents(argv[3], &bytes, &length, NULL))) return 1;
    gtk_widget_show_all(window);
    clipboard = gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
    g_timeout_add(80, transfer, window);
    gtk_main();
    return 0;
}
