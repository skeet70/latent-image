-- | The lens policy a linked fixed body declares through its marker words.
--
-- Owned code builds a lens-admitting peer policy only from a linked marker word of value 1:
-- @EmulatorOnly::new@ from @XM1_REQUIRES_LENS_SAFETY_CONTRACT@, @LenslessAccess::new@ from
-- @XM1_LENS_ABSENT_ONLY@, or posts to an attached lens with @XM1_LENS_BY_LAYER@ (@replacement/saclac/peers@), which a link
-- holds only beside the former, exactly one of the two being 1. The stager sees only these symbols and the
-- body bytes, not which policy the code constructs, so it refuses what it can see: both markers,
-- a repeated marker, or a marker outside the body or not 1. A body with neither marker admits no
-- lens-reaching post and stages unmarked.
module Replacement.FixedImage.LensPolicy (LensPolicy(..), Marker(..), lensPolicy) where

import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U

data LensPolicy = NoLensAdmission | EmulatorOnlyImage | LensAbsentOnlyImage | LensByLayerImage deriving (Eq, Show)

-- | A linked symbol: name, address and size.
data Marker = Marker String Word32 Word32 deriving (Eq, Show)

-- | The policy of a body whose first byte is at @base@, from its linked symbols.
lensPolicy :: Word32 -> B.ByteString -> [Marker] -> Either String LensPolicy
lensPolicy base body symbols = do
  emulator <- marked "XM1_REQUIRES_LENS_SAFETY_CONTRACT"
  layer <- word "XM1_LENS_BY_LAYER"
  absent <- word "XM1_LENS_ABSENT_ONLY"
  case (emulator, absent, layer) of
    (False, Nothing, Nothing) -> Right NoLensAdmission
    (True, Nothing, Nothing) -> Right EmulatorOnlyImage
    (False, Just 1, Nothing) -> Right LensAbsentOnlyImage
    (False, Just 1, Just 0) -> Right LensAbsentOnlyImage
    (False, Just 0, Just 1) -> Right LensByLayerImage
    _ -> Left "the image's lens markers name no one policy"
  where
    marked name = word name >>= maybe (Right False) (\value -> if value == 1 then Right True else Left ("invalid " ++ name))
    word name = case [marker | marker@(Marker symbol _ _) <- symbols, symbol == name] of
      [] -> Right Nothing
      [Marker _ address size]
        | size /= 4 || address < base || toInteger (address - base) + 4 > toInteger (B.length body) ->
            Left (name ++ " leaves the fixed body")
        | otherwise -> Right (Just (U.word32At body (fromIntegral (address - base))))
      _ -> Left ("duplicate " ++ name)
