-- | The image4 words a staged Root bank publishes, by owner: the loading and decoder veneers, the scanout
-- entry branches, the composed render unit's rows (#176) and the file-service words inside its retired extents.
module Replacement.ExecutableLoading.Image4Classes
  ( Image4Classes (..)
  , renderUnitRows
  , classifyImage4
  ) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.List (partition, sortOn)
import Data.Word (Word32)
import Emulation.ComposedUnit (PublishedWord (..), bindComposedImage, composedPublishedWords)
import Replacement.FileService.Native (extentContains)
import Replacement.FileService.StockRole (retiredRegions)
import Replacement.FixedImage.Record (Image (..), Publication (..), publication)
import qualified Replacement.Saclac.RenderUnit as Unit

data Image4Classes = Image4Classes
  { classVeneers :: [Publication]
  , classScanout :: [Publication]
  , classRenderUnit :: [Publication]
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

-- | IMAGE4 holds the expected VENEERS, SCANOUT and RENDER rows; every other word lies in a retired
-- file-service extent.
classifyImage4 :: [Publication] -> [Publication] -> [Publication] -> [Publication] -> Either String Image4Classes
classifyImage4 veneers scanout render image4 = do
  let (veneerRows, rest) = partition (within veneers) image4
      (renderRows, rest') = partition (within render) rest
      (scanoutRows, fileServiceRows) = partition (within scanout) rest'
  unless (same veneerRows veneers) (Left "image4 publications differ from the loading and decoder veneers")
  unless (same scanoutRows scanout) (Left "image4 publications differ from the scanout entry branches")
  unless (same renderRows render) (Left "image4 publications differ from the render unit's rows")
  unless (all (\row -> any (`extentContains` address row) retiredRegions) fileServiceRows)
    (Left "an image4 publication lies outside the loading, decoder, scanout, render-unit and file-service sites")
  pure (Image4Classes veneerRows scanoutRows renderRows fileServiceRows)
 where
  within expected row = address row `elem` map address expected
  same actual expected = sortOn address actual == sortOn address expected

address :: Publication -> Word32
address (Publication _ site _ _) = site
