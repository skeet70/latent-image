-- | The lens policy a linked fixed body declares through its marker words.
--
-- Owned code builds a lens-admitting peer policy only from a linked marker word of value 1:
-- @EmulatorOnly::new@ from @XM1_REQUIRES_LENS_SAFETY_CONTRACT@, @LenslessAccess::new@ from
-- @XM1_LENS_ABSENT_ONLY@ (@replacement/saclac/peers@). The stager sees only these symbols and the
-- body bytes, not which policy the code constructs, so it refuses what it can see: both markers,
-- a repeated marker, or a marker outside the body or not 1. A body with neither marker admits no
-- lens-reaching post and stages unmarked.
module Replacement.FixedImage.LensPolicy (LensPolicy(..), Marker(..), lensPolicy) where

import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U

data LensPolicy = NoLensAdmission | EmulatorOnlyImage | LensAbsentOnlyImage deriving (Eq, Show)

-- | A linked symbol: name, address and size.
data Marker = Marker String Word32 Word32 deriving (Eq, Show)

-- | The policy of a body whose first byte is at @base@, from its linked symbols.
lensPolicy :: Word32 -> B.ByteString -> [Marker] -> Either String LensPolicy
lensPolicy base body symbols = do
  emulator <- marked "XM1_REQUIRES_LENS_SAFETY_CONTRACT"
  absent <- marked "XM1_LENS_ABSENT_ONLY"
  case (emulator, absent) of
    (True, True) -> Left "image links both the emulator_only and the lens_absent_only marker"
    (True, False) -> Right EmulatorOnlyImage
    (False, True) -> Right LensAbsentOnlyImage
    (False, False) -> Right NoLensAdmission
  where
    marked name = case [marker | marker@(Marker symbol _ _) <- symbols, symbol == name] of
      [] -> Right False
      [Marker _ address size]
        | size /= 4 || address < base || toInteger (address - base) + 4 > toInteger (B.length body) ->
            Left (name ++ " leaves the fixed body")
        | U.word32At body (fromIntegral (address - base)) /= 1 -> Left ("invalid " ++ name)
        | otherwise -> Right True
      _ -> Left ("duplicate " ++ name)
