-- | The render unit in the fixed bank (#176): the menu engine with its wrapper, the modal dispatcher, the
-- render adapter and commands, the frame step and the presenter arms.
module Replacement.Saclac.RenderUnit
  ( unitRoots
  , unitServices
  , engineStackBytes
  , engineStackBand
  , engineStackPaint
  , RowKind (..)
  , UnitRow (..)
  , unitRows
  , rowBranch
  , unitPublications
  ) where

import Control.Monad (forM, unless)
import Data.Bits ((.&.), (.|.))
import Data.Word (Word32)
import qualified Replacement.FixedImage.Record as Fixed

-- | The unit's published entries, kept by the link.
unitRoots :: [String]
unitRoots =
  [ "rb_modal_entry", "rb_menu_engine_entry", "rb_render_tree_entry", "rb_render_picker_entry"
  , "rb_render_pane_entry", "rb_render_draw_root", "rb_render_frame_entry", "rb_render_present"
  , "rb_render_present_d40094" ]

-- | The stock services the unit calls by name: the `menu/recipe_bank_arm.S` trampolines it imports, and
-- the stock entries its linker bindings named in `menu/recipe_bank_ram_engine.ld`.
unitServices :: [(String, Word32)]
unitServices =
  [ ("rb_call_draw_root_prepare", 0x01166200), ("rb_call_loader_uidiv", 0x0004d978)
  , ("rb_call_modal_query", 0x0063a0f8), ("rb_call_redraw", 0x00d38d98), ("rb_call_stage_open", 0x00d3d858)
  , ("rb_call_transition", 0x00c12aac), ("rb_lifecycle_class", 0x0061d1f4), ("rb_lifecycle_current", 0x0061c93c)
  , ("rb_lifecycle_mode_d0", 0x006394d0), ("rb_lifecycle_node", 0x0061d154), ("rb_lifecycle_token", 0x0061d244)
  , ("rb_render_stock_6c7318", 0x006c7318), ("rb_render_stock_6d7f30", 0x006d7f30)
  , ("xm1_stock_61df44", 0x0061df44), ("xm1_stock_61d8a4", 0x0061d8a4), ("xm1_stock_61d59c", 0x0061d59c)
  , ("xm1_stock_61d618", 0x0061d618), ("xm1_stock_61d5f0", 0x0061d5f0), ("xm1_stock_61d65c", 0x0061d65c)
  , ("xm1_bank_current_selection", 0x006439e0), ("xm1_stock_635944", 0x00635944)
  , ("xm1_backup_diagnostic726c74", 0x00726c74), ("xm1_backup_write6a59b8", 0x006a59b8)
  , ("xm1_backup_report633594", 0x00633594) ]

-- | The engine stack above its guard band (`rb_menu_engine_entry`, `menu_engine/adapter/entry.S`); `engine-stack-gate-tests`
-- derives both.
engineStackBytes, engineStackBand :: Word32
engineStackBytes = 2432
engineStackBand = 296

-- | `RB_MENU_ENGINE_STACK_PAINT`, the fill of the stack and its band.
engineStackPaint :: Word32
engineStackPaint = 0xa5c3c3a5

-- | A stock entry's first word becomes a branch; a stock call site's `bl` keeps its link.
data RowKind = EntryBranch | CallSite deriving (Eq, Show)

data UnitRow = UnitRow
  { rowAddress :: Word32
  , rowStock :: Word32
  , rowKind :: RowKind
  , rowTarget :: String
  -- | The stock body the branch takes over, `[low, high)` after the entry word; a call site's callee stays stock.
  , rowBody :: Maybe (Word32, Word32)
  } deriving (Eq, Show)

-- | The 23 words: seven stock entries and the sixteen presenter call sites that pass event `0x816`
-- (ten to `0x00d3d894` or its forwarder `0x00d40760`, six to `0x00d40094`).
unitRows :: [UnitRow]
unitRows =
  [ UnitRow 0x00bfb028 0xe92d4ff0 EntryBranch "rb_modal_entry" (Just (0x00bfb02c, 0x00bfb124))
  , UnitRow 0x00bf95c8 0xe92d4818 EntryBranch "rb_menu_engine_entry" (Just (0x00bf95cc, 0x00bf95f4))
  , UnitRow 0x01164e1c 0xe92d4ff0 EntryBranch "rb_render_tree_entry" (Just (0x01164e20, 0x01165aa0))
  , UnitRow 0x01163f2c 0xe92d4ff0 EntryBranch "rb_render_picker_entry" (Just (0x01163f30, 0x01164e1c))
  , UnitRow 0x011662a0 0xe92d4ff0 EntryBranch "rb_render_pane_entry" (Just (0x011662a4, 0x011675ec))
  , UnitRow 0x0115815c 0xe92d4830 EntryBranch "rb_render_draw_root" (Just (0x01158160, 0x01158188))
  , UnitRow 0x006d7920 0xe92d49f0 EntryBranch "rb_render_frame_entry" (Just (0x006d7924, 0x006d7e00))
  ]
  ++ [ UnitRow site word CallSite "rb_render_present" Nothing
     | (site, word) <-
         [ (0x00c32404, 0xeb042d22), (0x00ca02c0, 0xeb027573), (0x00ca030c, 0xeb027560), (0x00ca4824, 0xeb02641a)
         , (0x00ca5070, 0xeb026207), (0x00cc464c, 0xeb01e490), (0x00d152a4, 0xeb00a17a), (0x00d449ac, 0xebffe3b8)
         , (0x00d44d24, 0xebffe2da), (0x00c2eba0, 0xeb0446ee) ] ]
  ++ [ UnitRow site word CallSite "rb_render_present_d40094" Nothing
     | (site, word) <-
         [ (0x00c2da10, 0xeb04499f), (0x00c2eb6c, 0xeb044548), (0x00c2f368, 0xeb044349), (0x00c2f39c, 0xeb04433c)
         , (0x00c32298, 0xeb04377d), (0x00c32360, 0xeb04374b) ] ]

-- | A row's published word: the A32 branch (entry) or branch-with-link (call site) from the row to TARGET.
rowBranch :: UnitRow -> Word32 -> Either String Word32
rowBranch row target = do
  let address = rowAddress row
      delta = toInteger target - toInteger address - 8
  unless (target .&. 3 == 0 && delta `mod` 4 == 0 && delta >= -0x2000000 && delta < 0x2000000)
    (Left ("render unit row leaves A32 branch range: " ++ rowTarget row))
  let link = case rowKind row of
        EntryBranch -> 0xea000000
        CallSite -> 0xeb000000
  pure (link .|. (fromInteger (delta `div` 4) .&. 0xffffff))

-- | Each row as a publication, its branch reaching the linked symbol. `stockWord` reads image 4 or 5
-- where the row lies in one and is `Nothing` elsewhere; a row whose stock word differs is refused.
unitPublications :: (Word32 -> Maybe Word32) -> (String -> Either String Word32) -> Either String [Fixed.Publication]
unitPublications stockWord symbol = forM unitRows $ \row -> do
  let address = rowAddress row
  case stockWord address of
    Just word | word /= rowStock row -> Left ("render unit row's stock word differs at " ++ show address)
    _ -> pure ()
  new <- symbol (rowTarget row) >>= rowBranch row
  Fixed.publication address (rowStock row) new
