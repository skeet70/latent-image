//! Binds generated menu labels to an ordinary host picker visit.
use super::{MenuIdentity, MenuRow, RowContent, ViewSource};
use menu_engine::{frame::RowIndex, state::OpenNode, tree::{Label, NodeRef, Row, RowChild, StringId, Tree, TreeIdentity, Values}};
use ordinary_application::RenderTarget;
use render_commands::{CatalogTextId, DrawList, SurfaceId, TextRef, producer::{MenuLayout, MenuStyle, ResourceContent}};

/// Field order in the four-word label record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Column { PreviewIcon, ListIcon, Help, Name }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LabelError { WrongTree, UnknownNode, MissingRows, MissingLabels, CountMismatch, WrongRow, WrongVisit, NotCatalogText(StringId), Secondary(SurfaceId) }

/// Tree identity covers node/row compatibility. A label-only overlay revision
/// requires separate provenance; the stock generator pins its input tables.
pub struct LabelTable<'a> { pub tree: TreeIdentity, pub by_node: &'a [Option<&'a [Label]>] }
impl<'a> LabelTable<'a> {
    pub fn bind(&self, tree: &Tree, node: NodeRef) -> Result<NodeLabels<'a>, LabelError> {
        if self.tree != tree.identity { return Err(LabelError::WrongTree); }
        if self.by_node.len() != tree.nodes.len() { return Err(LabelError::CountMismatch); }
        let Values::Rows(rows) = tree.node(node).ok_or(LabelError::UnknownNode)?.values else { return Err(LabelError::MissingRows); };
        let labels = self.by_node[node.index()].ok_or(LabelError::MissingLabels)?;
        if rows.len() != labels.len() { return Err(LabelError::CountMismatch); }
        Ok(NodeLabels { tree: tree.identity, node, rows, labels })
    }
}

pub struct NodeLabels<'a> { tree: TreeIdentity, node: NodeRef, rows: &'static [Row], labels: &'a [Label] }
impl NodeLabels<'_> {
    /// `index` is the raw tree row, including hidden rows.
    pub fn field(&self, index: RowIndex, expected: Row, column: Column) -> Result<StringId, LabelError> {
        let i = index.get() as usize;
        if self.rows.get(i) != Some(&expected) { return Err(LabelError::WrongRow); }
        let label = self.labels[i];
        Ok(match column { Column::PreviewIcon => label.preview_icon, Column::ListIcon => label.list_icon,
            Column::Help => label.help, Column::Name => label.name })
    }
}

/// OSD-only ordinary IMAGE SIZE picker with caller-supplied layout/style.
pub struct ImageSizePickerView<'a> { labels: NodeLabels<'a>, layout: MenuLayout, style: MenuStyle }
impl<'a> ImageSizePickerView<'a> {
    pub fn new(labels: NodeLabels<'a>, layout: MenuLayout, style: MenuStyle) -> Self { Self { labels, layout, style } }
    fn visit<S: ?Sized>(&self, target: &RenderTarget<'_, S>, menu: MenuIdentity) -> Result<(), LabelError> {
        if target.tree().identity != self.labels.tree || menu.tree != self.labels.tree { return Err(LabelError::WrongTree); }
        if target.opening_pair().is_none() || target.engine().node != OpenNode::Tree(self.labels.node) || menu.node != self.labels.node {
            return Err(LabelError::WrongVisit);
        }
        Ok(())
    }
}
impl<'assets, S: ?Sized> ViewSource<'assets, S> for ImageSizePickerView<'_> {
    type Error = LabelError;
    fn menu_layout(&mut self, target: &RenderTarget<'_, S>, menu: MenuIdentity) -> Result<(MenuLayout, MenuStyle), Self::Error> {
        self.visit(target, menu)?;
        Ok((self.layout, self.style))
    }
    fn row_content(&mut self, target: &RenderTarget<'_, S>, menu: MenuIdentity, row: MenuRow) -> Result<RowContent<'assets>, Self::Error> {
        self.visit(target, menu)?;
        if row.child != RowChild::Leaf { return Err(LabelError::WrongRow); }
        let raw = self.labels.field(row.index, Row { token: row.token, child: row.child }, Column::ListIcon)?;
        // Special labels at 0x83c and above do not use the ordinary language table.
        if !(1..0x83c).contains(&raw.get()) { return Err(LabelError::NotCatalogText(raw)); }
        let id = CatalogTextId::new(raw.get()).expect("ordinary catalog range");
        Ok(RowContent { label: ResourceContent::Text(TextRef::Catalog(id)), value: None })
    }
    fn secondary(&mut self, _: &RenderTarget<'_, S>, surface: SurfaceId) -> Result<DrawList<'assets>, Self::Error> {
        Err(LabelError::Secondary(surface))
    }
}
