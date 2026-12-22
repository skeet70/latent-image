-- | G2's reference census: every aligned word of the scanned images that names an address inside an extent from
-- outside it, other than the extent's entry. A word at a site inside code that decodes as an A32 branch names its
-- target; any other word names its own value, so pointer tables and literal pools count as references.
module Replacement.ShimCheck.ReferenceCensus
  ( Extent (..)
  , Reference (..)
  , ReferenceKind (..)
  , references
  ) where

import qualified A32
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import Data.List (find)
import Data.Word (Word32)

-- | Half-open `[extentLow, extentHigh)`; references to `extentEntry` are not counted.
data Extent = Extent {extentEntry :: Word32, extentLow :: Word32, extentHigh :: Word32} deriving (Eq, Show)

data ReferenceKind = Branch {branchLinks :: Bool} | Literal deriving (Eq, Show)

data Reference = Reference
  { referenceKind :: ReferenceKind
  , referenceSite :: Word32
  , referenceWord :: Word32
  , referenceTarget :: Word32
  , referenceExtent :: Extent
  }
  deriving (Eq, Show)

word32 :: B.ByteString -> Int -> Word32
word32 bytes at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (at + i))) 0 [0 .. 3]

-- | The references into `extents` from `images` (base address and bytes), in image then site order; `inCode` says
-- whether a site holds code.
references :: (Word32 -> Bool) -> [(Word32, B.ByteString)] -> [Extent] -> [Reference]
references inCode images extents =
  [ Reference kind site word target extent
  | (base, bytes) <- images
  , offset <- [0, 4 .. B.length bytes - 4]
  , let site = base + fromIntegral offset
        word = word32 bytes offset
  , let (kind, target)
          | inCode site, A32.Branch _ linked to <- A32.decode site word = (Branch linked, to)
          | otherwise = (Literal, word)
  , Just extent <- [find (\e -> extentLow e <= target && target < extentHigh e) extents]
  , target /= extentEntry extent
  , site < extentLow extent || site >= extentHigh extent
  ]
