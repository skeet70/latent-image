use menu_engine::{frame::{MenuClass, NodeId, NodeType, RowIndex, RowToken, RowsPerPage}, tree::*};
use ordinary_render::picker_labels::{Column, LabelTable};

include!(env!("RB_STOCK_PICKER_TREE"));
include!(env!("RB_STOCK_PICKER_LABELS"));

#[test]
fn ordinary_shooting_picker_resolves_all_nine_generated_main_labels() {
    let mut choices = TREE.nodes.iter().enumerate().filter(|(_, n)| n.id.get() == 1 && n.class.get() == 0xf6);
    let (index, _) = choices.next().unwrap();
    assert!(choices.next().is_none());
    let labels = LABELS.bind(&TREE, NodeRef::new(index.try_into().unwrap())).unwrap();
    // Independently inspected decoded X-M1 tables; the displayed resources do
    // not advance by the visible ordinal across the two sparse-token gaps.
    for (raw, (token, main)) in [(1, 0x4f0), (2, 0x4f2), (3, 0x4f4), (5, 0x4f8), (6, 0x4fa),
        (7, 0x4fc), (9, 0x500), (10, 0x502), (11, 0x504)].into_iter().enumerate() {
        let row = Row { token: RowToken::new(token), child: RowChild::Leaf };
        assert_eq!(labels.field(RowIndex::new(raw as u32), row, Column::ListIcon).unwrap().get(), main);
    }
}
