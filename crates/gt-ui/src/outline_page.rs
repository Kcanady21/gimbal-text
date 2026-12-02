// SPDX-License-Identifier: GPL-3.0-or-later
//! The Outline sidebar page and its filtered tree.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gt_core::outline::{self, Symbol};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use lsp_types::{CompletionItemKind as Icon, Position, Range, SymbolKind as Kind};

use crate::look::tokens::{GAP_S, TEXT_SMALL, scaled};

struct Row {
    symbols: Rc<Vec<Symbol>>,
    path: Vec<usize>,
}

impl Row {
    fn symbol(&self) -> &Symbol {
        let mut level = self.symbols.as_slice();
        let (&last, ancestors) = self.path.split_last().expect("symbol path");
        for &index in ancestors {
            level = &level[index].children;
        }
        &level[last]
    }
}

fn rows(symbols: &Rc<Vec<Symbol>>, path: &[usize], count: usize) -> Vec<glib::BoxedAnyObject> {
    (0..count)
        .map(|index| {
            let mut path = path.to_vec();
            path.push(index);
            glib::BoxedAnyObject::new(Row {
                symbols: symbols.clone(),
                path,
            })
        })
        .collect()
}

pub(crate) struct OutlinePage {
    pub(crate) root: gtk::Box,
    pub(crate) filter: gtk::SearchEntry,
    pub(crate) list: gtk::ListView,
    source: gtk::Label,
    empty: gtk::Label,
    scroller: gtk::ScrolledWindow,
    store: gio::ListStore,
    tree: gtk::TreeListModel,
    selection: gtk::SingleSelection,
    symbols: RefCell<Vec<Symbol>>,
    visible: RefCell<Rc<Vec<Symbol>>>,
    scale: Cell<f64>,
    accent: RefCell<String>,
    icons: RefCell<HashMap<&'static str, gdk::Texture>>,
}

impl OutlinePage {
    pub(crate) fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("gl-outline-page");
        root.add_css_class("gl-tree");
        root.set_vexpand(true);

        let head = gtk::Box::new(gtk::Orientation::Vertical, 0);
        head.add_css_class("gl-outline-head");
        let filter = gtk::SearchEntry::new();
        filter.add_css_class("gl-field");
        filter.set_placeholder_text(Some("Filter symbols"));
        filter.set_width_chars(1);
        filter.update_property(&[gtk::accessible::Property::Label("Filter symbols")]);
        head.append(&filter);
        let source = gtk::Label::new(None);
        source.add_css_class("gl-outline-source");
        source.set_xalign(0.0);
        source.set_ellipsize(pango::EllipsizeMode::End);
        source.set_visible(false);
        head.append(&source);
        root.append(&head);

        let empty = gtk::Label::new(Some("No outline for this file"));
        empty.add_css_class("gl-tree-empty");
        empty.set_wrap(true);
        root.append(&empty);

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let tree = gtk::TreeListModel::new(store.clone(), false, false, |item| {
            let row = item.downcast_ref::<glib::BoxedAnyObject>()?.borrow::<Row>();
            let count = row.symbol().children.len();
            if count == 0 {
                return None;
            }
            let children = gio::ListStore::new::<glib::BoxedAnyObject>();
            children.splice(0, 0, &rows(&row.symbols, &row.path, count));
            Some(children.upcast())
        });
        let selection = gtk::SingleSelection::new(Some(tree.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::ListItemFactory>);
        list.add_css_class("gl-tree-list");
        list.set_single_click_activate(true);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&list));
        scroller.set_visible(false);
        root.append(&scroller);

        let page = Rc::new(Self {
            root,
            filter,
            list,
            source,
            empty,
            scroller,
            store,
            tree,
            selection,
            symbols: RefCell::default(),
            visible: RefCell::default(),
            scale: Cell::new(1.0),
            accent: RefCell::new(String::new()),
            icons: RefCell::default(),
        });
        page.install_factory();
        page
    }

    pub(crate) fn set_symbols(&self, source: Option<&str>, symbols: Vec<Symbol>) {
        let header = source.map_or_else(String::new, |source| format!("From {source}"));
        self.source.set_text(&header);
        self.source.set_visible(source.is_some());
        *self.symbols.borrow_mut() = symbols;
        self.refilter();
    }

    pub(crate) fn refilter(&self) {
        let symbols = self.symbols.borrow();
        let query = self.filter.text();
        let filtering = !query.trim().is_empty();
        let visible = Rc::new(outline::filter(&symbols, &query));
        self.empty.set_label(if symbols.is_empty() {
            "No outline for this file"
        } else {
            "No matching symbols"
        });
        self.empty.set_visible(visible.is_empty());
        self.scroller.set_visible(!visible.is_empty());
        self.store
            .splice(0, self.store.n_items(), &rows(&visible, &[], visible.len()));
        *self.visible.borrow_mut() = visible;
        let mut position = 0;
        while let Some(row) = self.tree.row(position) {
            if (filtering || row.depth() < 2) && row.is_expandable() {
                row.set_expanded(true);
            }
            position += 1;
        }
    }

    pub(crate) fn range(&self, position: u32) -> Option<Range> {
        let item = self
            .tree
            .row(position)?
            .item()?
            .downcast::<glib::BoxedAnyObject>()
            .ok()?;
        Some(item.borrow::<Row>().symbol().selection_range)
    }

    pub(crate) fn follow(&self, point: Position) -> Option<String> {
        let visible = self.visible.borrow();
        let Some(path) = outline::innermost(&visible, point) else {
            self.selection.set_selected(gtk::INVALID_LIST_POSITION);
            return None;
        };
        let mut row = self.tree.child_row(path[0] as u32)?;
        for &index in &path[1..] {
            row.set_expanded(true);
            row = row.child_row(index as u32)?;
        }
        let position = row.position();
        let changed = self.selection.selected() != position;
        self.selection.set_selected(position);
        self.list
            .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        if !changed {
            return None;
        }
        let item = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
        Some(item.borrow::<Row>().symbol().path.clone())
    }

    pub(crate) fn set_scale(self: &Rc<Self>, scale: f64) {
        if self.scale.replace(scale) != scale {
            self.install_factory();
        }
    }

    pub(crate) fn set_accent(self: &Rc<Self>, accent: String) {
        if self.accent.borrow().as_str() != accent {
            *self.accent.borrow_mut() = accent;
            self.install_factory();
        }
    }

    fn install_factory(self: &Rc<Self>) {
        self.icons.borrow_mut().clear();
        let factory = gtk::SignalListItemFactory::new();
        let scale = self.scale.get();
        factory.connect_setup(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().expect("list item");
            let expander = gtk::TreeExpander::new();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.add_css_class("gl-tree-row");
            row.set_hexpand(true);
            let icon = gtk::Image::new();
            icon.add_css_class("gl-outline-icon");
            row.append(&icon);
            let name = row_label("gl-outline-name");
            // Start at the natural width: the name must win the first
            // allocation. `fit_row` switches to ellipsizing only when the name
            // alone is wider than the row.
            name.set_ellipsize(pango::EllipsizeMode::None);
            row.append(&name);
            let detail = row_label("gl-outline-detail");
            detail.set_hexpand(true);
            row.append(&detail);
            expander.set_child(Some(&row));
            item.set_child(Some(&expander));

            let name_icon = icon.clone();
            let name_label = name.clone();
            let name_detail = detail.clone();
            row.connect_notify_local(Some("width"), move |row, _| {
                fit_row(scale, row, &name_icon, &name_label, &name_detail);
            });
        });
        let weak = Rc::downgrade(self);
        factory.connect_bind(move |_, object| {
            let Some(page) = weak.upgrade() else { return };
            let item = object.downcast_ref::<gtk::ListItem>().expect("list item");
            let Some(tree_row) = item.item().and_downcast::<gtk::TreeListRow>() else {
                return;
            };
            let Some(data) = tree_row.item().and_downcast::<glib::BoxedAnyObject>() else {
                return;
            };
            let data = data.borrow::<Row>();
            let symbol = data.symbol();
            let expander = item
                .child()
                .and_downcast::<gtk::TreeExpander>()
                .expect("outline expander");
            expander.set_list_row(Some(&tree_row));
            let row = expander.child().expect("outline row");
            let icon = row
                .first_child()
                .and_downcast::<gtk::Image>()
                .expect("outline icon");
            let name = icon
                .next_sibling()
                .and_downcast::<gtk::Label>()
                .expect("outline name");
            let detail = name
                .next_sibling()
                .and_downcast::<gtk::Label>()
                .expect("outline detail");
            let (kind, tooltip) = kind_icon(symbol.kind);
            if let Some(texture) = page.icon(kind) {
                icon.set_paintable(Some(&texture));
            } else {
                icon.set_icon_name(Some("text-x-generic-symbolic"));
            }
            icon.set_tooltip_text(Some(tooltip));
            name.set_label(&symbol.name);
            row.set_tooltip_text(Some(&symbol.path));
            name.set_tooltip_text(Some(&symbol.path));
            detail.set_label(symbol.detail.as_deref().unwrap_or_default());
            detail.set_visible(
                symbol
                    .detail
                    .as_ref()
                    .is_some_and(|detail| !detail.is_empty()),
            );
            detail.set_tooltip_text(symbol.detail.as_deref());
            if let Some(row) = row.downcast_ref::<gtk::Box>() {
                fit_row(page.scale.get(), row, &icon, &name, &detail);
                let weak = Rc::downgrade(&page);
                let row = row.clone();
                let icon = icon.clone();
                let name = name.clone();
                let detail = detail.clone();
                glib::idle_add_local_once(move || {
                    if let Some(page) = weak.upgrade() {
                        fit_row(page.scale.get(), &row, &icon, &name, &detail);
                    }
                });
            }
        });
        factory.connect_unbind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().expect("list item");
            if let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() {
                expander.set_list_row(None);
            }
        });
        self.list.set_factory(Some(&factory));
    }

    fn icon(&self, kind: Icon) -> Option<gdk::Texture> {
        let name = gt_core::lsp::requests::kind_icon(Some(kind));
        if let Some(texture) = self.icons.borrow().get(name) {
            return Some(texture.clone());
        }
        let accent = self.accent.borrow();
        let size = scaled(TEXT_SMALL, self.scale.get());
        let pixbuf = crate::completion::kind_pixbuf(Some(kind), &accent, size)?;
        #[allow(deprecated)]
        let texture = gdk::Texture::for_pixbuf(&pixbuf);
        self.icons.borrow_mut().insert(name, texture.clone());
        Some(texture)
    }

    #[cfg(test)]
    pub(crate) fn displayed_names(&self) -> Vec<String> {
        (0..self.tree.n_items())
            .filter_map(|index| {
                let item = self
                    .tree
                    .row(index)?
                    .item()?
                    .downcast::<glib::BoxedAnyObject>()
                    .ok()?;
                Some(item.borrow::<Row>().symbol().name.clone())
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn displayed_paths(&self) -> Vec<String> {
        (0..self.tree.n_items())
            .filter_map(|index| {
                let item = self
                    .tree
                    .row(index)?
                    .item()?
                    .downcast::<glib::BoxedAnyObject>()
                    .ok()?;
                Some(item.borrow::<Row>().symbol().path.clone())
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn selected_name(&self) -> Option<String> {
        let row = self
            .selection
            .selected_item()
            .and_downcast::<gtk::TreeListRow>()?;
        let item = row.item().and_downcast::<glib::BoxedAnyObject>()?;
        Some(item.borrow::<Row>().symbol().name.clone())
    }

    #[cfg(test)]
    pub(crate) fn selected_path(&self) -> Option<String> {
        let row = self
            .selection
            .selected_item()
            .and_downcast::<gtk::TreeListRow>()?;
        let item = row.item().and_downcast::<glib::BoxedAnyObject>()?;
        Some(item.borrow::<Row>().symbol().path.clone())
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> (String, Vec<Symbol>) {
        (self.source.text().into(), self.symbols.borrow().clone())
    }
}

fn row_label(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label
}

/// Whether the name fits at its natural width, and whether the detail has
/// room after it. The name always wins: when it does not fit alone, the
/// detail is hidden and the name ellipsizes.
fn row_fit(
    available: i32,
    name_natural: i32,
    detail_minimum: i32,
    has_detail: bool,
) -> (bool, bool) {
    let name_full = available >= name_natural;
    let show_detail = name_full && has_detail && available - name_natural >= detail_minimum;
    (name_full, show_detail)
}

/// Keep the name at its natural width whenever it fits. The detail takes what
/// is left; when the name alone is too wide, the detail disappears and the
/// name ellipsizes. The row's padding and the icon are not available to
/// either label.
fn fit_row(scale: f64, row: &gtk::Box, icon: &gtk::Image, name: &gtk::Label, detail: &gtk::Label) {
    let width = row.width();
    if width <= 0 {
        return;
    }
    let (_, icon_natural, _, _) = icon.measure(gtk::Orientation::Horizontal, -1);
    let (_, name_natural, _, _) = name.measure(gtk::Orientation::Horizontal, -1);
    // Measure the detail even while it is hidden; a hidden widget measures 0.
    let visible = detail.is_visible();
    if !visible {
        detail.set_visible(true);
    }
    let (detail_minimum, _, _, _) = detail.measure(gtk::Orientation::Horizontal, -1);
    if !visible {
        detail.set_visible(false);
    }
    let available = width - 2 * scaled(GAP_S, scale) - icon_natural;
    let (name_full, show_detail) = row_fit(
        available,
        name_natural,
        detail_minimum,
        !detail.text().is_empty(),
    );
    name.set_ellipsize(if name_full {
        pango::EllipsizeMode::None
    } else {
        pango::EllipsizeMode::End
    });
    name.set_hexpand(!name_full);
    detail.set_visible(show_detail);
}

fn kind_icon(kind: Kind) -> (Icon, &'static str) {
    match kind {
        Kind::FILE => (Icon::FILE, "File"),
        Kind::MODULE => (Icon::MODULE, "Module"),
        Kind::NAMESPACE => (Icon::MODULE, "Namespace"),
        Kind::PACKAGE => (Icon::MODULE, "Package"),
        Kind::CLASS => (Icon::CLASS, "Class"),
        Kind::METHOD => (Icon::METHOD, "Method"),
        Kind::PROPERTY => (Icon::PROPERTY, "Property"),
        Kind::FIELD => (Icon::FIELD, "Field"),
        Kind::CONSTRUCTOR => (Icon::CONSTRUCTOR, "Constructor"),
        Kind::ENUM => (Icon::ENUM, "Enum"),
        Kind::INTERFACE => (Icon::INTERFACE, "Interface"),
        Kind::FUNCTION => (Icon::FUNCTION, "Function"),
        Kind::VARIABLE => (Icon::VARIABLE, "Variable"),
        Kind::CONSTANT => (Icon::CONSTANT, "Constant"),
        Kind::STRING => (Icon::TEXT, "String"),
        Kind::NUMBER => (Icon::VALUE, "Number"),
        Kind::BOOLEAN => (Icon::VALUE, "Boolean"),
        Kind::ARRAY => (Icon::SNIPPET, "Array"),
        Kind::OBJECT => (Icon::STRUCT, "Object"),
        Kind::KEY => (Icon::KEYWORD, "Key"),
        Kind::NULL => (Icon::VALUE, "Null"),
        Kind::ENUM_MEMBER => (Icon::ENUM_MEMBER, "Enum member"),
        Kind::STRUCT => (Icon::STRUCT, "Struct"),
        Kind::EVENT => (Icon::EVENT, "Event"),
        Kind::OPERATOR => (Icon::OPERATOR, "Operator"),
        Kind::TYPE_PARAMETER => (Icon::TYPE_PARAMETER, "Type parameter"),
        _ => (Icon::TEXT, "Symbol"),
    }
}

#[cfg(test)]
mod tests {
    use super::row_fit;

    #[test]
    fn the_name_keeps_its_width_and_the_detail_gives_way() {
        // Both fit.
        assert_eq!(row_fit(240, 150, 60, true), (true, true));
        // The name fits; the detail is ellipsized in the remaining 80 px.
        assert_eq!(row_fit(230, 150, 60, true), (true, true));
        // No room for even the detail's ellipsis: it disappears.
        assert_eq!(row_fit(165, 150, 18, true), (true, false));
        // No detail at all.
        assert_eq!(row_fit(240, 150, 0, false), (true, false));
        // The name alone is wider than the row: it ellipsizes.
        assert_eq!(row_fit(140, 150, 18, true), (false, false));
        assert_eq!(row_fit(150, 150, 18, true), (true, false));
    }
}
