-- | Static stack bounds for the render unit's 23 published rows in the composed bank, each against the stock task
-- its target runs on: task 1 for the modal dispatcher, the engine wrapper and the presenter arms, task 33 for the
-- drawers and the draw root, task 73 for the frame step.
module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (forM, forM_, unless)
import qualified Data.ByteString as B
import Data.List (find)
import Data.Word (Word32)
import EngineStack (StackBudget (..), checkTaskOneStack, stackDepth, taskOneBudget)
import Numeric (showHex)
import qualified RenderStack as R
import qualified Replacement.Saclac.RenderUnit as Unit
import System.Environment (getArgs)
import System.Exit (exitFailure)

data Bound = Bound
  { boundTarget :: String
  , boundTask :: String
  , boundBytes :: Word32
  , boundBudget :: Word32
  }

unitBounds :: ELF.Elf -> Either String [Bound]
unitBounds elf = do
  let code = [(ELF.sectionAddress s, ELF.sectionSize s) | s <- ELF.elfSections elf, ELF.sectionExecutable s, ELF.sectionAllocated s]
      inside address = any (\(start, size) -> start <= address && address - start < size) code
      depth name = either (Left . show) Right (stackDepth elf inside name)
      margin = budgetStockMargin taskOneBudget
      taskOneLimit = budgetHeadroom taskOneBudget - margin
      entry name task report = Bound name task (R.entryDepth report + R.entryStockMargin report) (R.entryHeadroom report)
  (modal, wrapper) <- checkTaskOneStack taskOneBudget elf inside
  render <- R.checkRenderStack R.UnitDrawRoot elf inside
  root <- depth "rb_render_draw_root"
  frame <- R.checkRenderFrameStack elf inside
  -- The presenter call sites lie in modal machine actions, below the modal dispatcher on task 1; each arm is
  -- charged on top of the dispatcher and the wrapper.
  presenters <- forM ["rb_render_present", "rb_render_present_d40094"] $ \name -> do
    arm <- depth name
    pure (Bound name "1, below the modal dispatcher" (modal + wrapper + arm) taskOneLimit)
  pure $
    [ Bound "rb_modal_entry" "1" (modal + wrapper) taskOneLimit
    , Bound "rb_menu_engine_entry" "1" (modal + wrapper) taskOneLimit
    , entry "rb_render_tree_entry" "33" (R.reportTree render)
    , entry "rb_render_picker_entry" "33" (R.reportPicker render)
    , entry "rb_render_pane_entry" "33, below the draw root" (R.reportPane render)
    , Bound "rb_render_draw_root" "33" (root + margin) (4096 - 96)
    , Bound "rb_render_frame_entry" "73" (R.entryDepth frame) (R.entryHeadroom frame)
    ] ++ presenters

main :: IO ()
main = do
  arguments <- getArgs
  elfPath <- case arguments of
    [path] -> pure path
    _ -> failWith "usage: render-unit-stack-tests SACLAC_IMAGE_ELF"
  elf <- B.readFile elfPath >>= either failWith pure . ELF.parseElf
  bounds <- either failWith pure (unitBounds elf)
  forM_ Unit.unitRows $ \row -> case find ((== Unit.rowTarget row) . boundTarget) bounds of
    Nothing -> failWith ("render unit row 0x" ++ showHex (Unit.rowAddress row) "" ++ " has no stack bound: " ++ Unit.rowTarget row)
    Just bound -> do
      putStrLn ("0x" ++ showHex (Unit.rowAddress row) "" ++ " " ++ boundTarget bound ++ ", task " ++ boundTask bound
        ++ ": " ++ show (boundBytes bound) ++ " of " ++ show (boundBudget bound) ++ " bytes")
      unless (boundBytes bound <= boundBudget bound) (failWith (boundTarget bound ++ " exceeds its budget"))
  putStrLn ("render unit stack bounds passed: " ++ show (length Unit.unitRows) ++ " rows")

failWith :: String -> IO a
failWith message = putStrLn ("FAIL: " ++ message) >> exitFailure
