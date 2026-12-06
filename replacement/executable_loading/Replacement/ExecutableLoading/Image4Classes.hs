-- | The image4 words a staged Root bank publishes, by owner: the loading and decoder veneers, the scanout
-- entry branches, the composed render unit's rows (#176), the owned heap-extend branches (#182) and the
-- file-service words inside its retired extents.
module Replacement.ExecutableLoading.Image4Classes
  ( Expected (..)
  , Image4Classes (..)
  , renderUnitRows
  , heapBreakRows
  , classifyImage4
  ) where

import qualified ArmElf as ELF
import Control.Monad (forM, unless)
import Data.Bits ((.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (partition, sortOn)
import Data.Word (Word32)
import Emulation.ComposedUnit (PublishedWord (..), bindComposedImage, composedPublishedWords)
import Numeric (showHex)
import Replacement.FileService.Native (extentContains)
import Replacement.FileService.StockRole (retiredRegions)
import Replacement.FixedImage.Record (Image (..), Publication (..), publication)
import Replacement.Saclac.Artifact (heapEntries)
import qualified Replacement.Saclac.RenderUnit as Unit

-- | The rows each bound class must hold.
data Expected = Expected
  { expectedVeneers :: [Publication]
  , expectedScanout :: [Publication]
  , expectedRenderUnit :: [Publication]
  , expectedHeapBreak :: [Publication]
  } deriving (Eq, Show)

data Image4Classes = Image4Classes
  { classVeneers :: [Publication]
  , classScanout :: [Publication]
  , classRenderUnit :: [Publication]
  , classHeapBreak :: [Publication]
  , classFileService :: [Publication]
  } deriving (Eq, Show)

-- | The render unit's image4 rows, bound from the bank ELF and the staged publications; none when no unit
-- row lies among IMAGE4.
renderUnitRows :: B.ByteString -> B.ByteString -> [Publication] -> Either String [Publication]
renderUnitRows elf publications image4
  | not (any ((`elem` map Unit.rowAddress Unit.unitRows) . address) image4) = Right []
  | otherwise = do
      image <- bindComposedImage elf publications
      rows <- sequence
        [ publication site (Unit.rowStock row) value
        | PublishedWord site value <- composedPublishedWords image, row <- Unit.unitRows, Unit.rowAddress row == site ]
      pure [row | row@(Publication Image4 _ _ _) <- rows]

-- | IMAGE4's heap-extend rows, each the A32 branch to its entry's symbol in the bank ELF; none when IMAGE4
-- publishes no heap entry.
heapBreakRows :: B.ByteString -> [Publication] -> Either String [Publication]
heapBreakRows elfBytes image4
  | not (any ((`elem` map fst heapEntries) . address) image4) = Right []
  | otherwise = do
      elf <- ELF.parseElf elfBytes
      forM heapEntries $ \(site, name) -> do
        target <- case [ ELF.symbolValue defined | defined <- ELF.elfSymbols elf
                       , ELF.symbolName defined == name, ELF.symbolSection defined /= ELF.Undefined ] of
          [value] -> Right value
          [] -> Left ("the bank ELF lacks " ++ name)
          _ -> Left ("the bank ELF defines " ++ name ++ " more than once")
        let delta = toInteger target - toInteger site - 8
        unless (target .&. 3 == 0 && delta >= -0x2000000 && delta < 0x2000000) (Left (name ++ " leaves A32 branch range"))
        let branch = 0xea000000 .|. (fromInteger (delta `div` 4) .&. 0xffffff)
        case [row | row@(Publication _ at _ _) <- image4, at == site] of
          [row@(Publication _ _ _ new)] | new == branch -> Right row
          [_] -> Left ("the image4 publication at 0x" ++ showHex site " is not the branch to " ++ name)
          _ -> Left ("the image4 publications lack the heap entry at 0x" ++ showHex site "")

-- | IMAGE4 holds the expected rows of each bound class; every other word lies in a retired file-service extent.
classifyImage4 :: Expected -> [Publication] -> Either String Image4Classes
classifyImage4 expected image4 = do
  let (veneerRows, rest) = partition (within (expectedVeneers expected)) image4
      (renderRows, rest') = partition (within (expectedRenderUnit expected)) rest
      (heapRows, rest'') = partition (within (expectedHeapBreak expected)) rest'
      (scanoutRows, fileServiceRows) = partition (within (expectedScanout expected)) rest''
  unless (same veneerRows (expectedVeneers expected)) (Left "image4 publications differ from the loading and decoder veneers")
  unless (same scanoutRows (expectedScanout expected)) (Left "image4 publications differ from the scanout entry branches")
  unless (same renderRows (expectedRenderUnit expected)) (Left "image4 publications differ from the render unit's rows")
  unless (same heapRows (expectedHeapBreak expected)) (Left "image4 publications differ from the heap-extend branches")
  unless (all (\row -> any (`extentContains` address row) retiredRegions) fileServiceRows)
    (Left "an image4 publication lies outside the loading, decoder, scanout, render-unit, heap-break and file-service sites")
  pure (Image4Classes veneerRows scanoutRows renderRows heapRows fileServiceRows)
 where
  within rows row = address row `elem` map address rows
  same actual rows = sortOn address actual == sortOn address rows

address :: Publication -> Word32
address (Publication _ site _ _) = site
