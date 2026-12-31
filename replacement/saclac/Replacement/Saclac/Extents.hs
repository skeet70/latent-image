-- | The code ranges whose fetches a Root interface receipt must show: stock's three retired bodies and the fixed image.
module Replacement.Saclac.Extents (Extent (..), extents, fixedExtent) where

import Data.Word (Word32)
import qualified Replacement.FixedImage.Layout as Fixed

data Extent = Extent
  { extentLow :: Word32
  , extentHigh :: Word32
  } deriving (Eq, Show)

extents :: [Extent]
extents = [Extent 0xefca6c 0xefcb88, Extent 0xefcb88 0xefd2fc, Extent 0xf01bc8 0xf01c48]

fixedExtent :: Extent
fixedExtent = Extent (Fixed.imageBase + Fixed.headerBytes) Fixed.imageLimit
