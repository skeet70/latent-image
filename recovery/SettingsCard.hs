-- | The settings file `xm1set.bin` of `//replacement/settings_file` on a prepared card: two neighbouring allocation units
-- with an empty slot at the start of each.
module SettingsCard
  ( SettingsPlace (..), readSettingsPlace, emptySlot, renderSettingsCard, settingsFileName, slotBytes
  ) where

import Control.Monad (unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Word (Word32, Word64)
import Replacement.FixedImage.Record (crc32)
import SdBootCard

settingsFileName :: String
settingsFileName = "xm1set.bin"

slotBytes :: Int
slotBytes = 4096

-- | The fields of `card_a::PreparedFile`.
data SettingsPlace = SettingsPlace
  { placeDirectory :: Word32
  , placeEntry :: Word32
  , placeFirstCluster :: Word32
  , placeBytes :: Word32
  , placeFat :: Word32
  , placeSlots :: (Word32, Word32)
  } deriving (Eq, Show)

littleEndian :: Int -> Word32 -> B.ByteString
littleEndian count value = B.pack [fromIntegral (value `shiftR` (8 * i)) | i <- [0 .. count - 1]]

-- | A slot of generation 0 that belongs to no body yet.
emptySlot :: (Word32, Word32) -> B.ByteString
emptySlot (first, second) = body <> littleEndian 4 (crc32 body)
  where
    fields = B.concat [BC.pack "XM1SET01", littleEndian 2 1, littleEndian 2 64, littleEndian 4 64, B.replicate 8 0
      , littleEndian 4 first, littleEndian 4 second]
    body = fields <> B.replicate (slotBytes - 4 - B.length fields) 0

contentsAt :: Int -> (Word32, Word32) -> B.ByteString
contentsAt unitBytes slots = B.concat (replicate 2 (emptySlot slots <> B.replicate (unitBytes - slotBytes) 0))

unitBytesOf :: Geometry -> Int
unitBytesOf geometry = fromIntegral (geometryClusterSectors geometry) * 512

-- | 'renderCard' with the settings file after FILES.
renderSettingsCard :: Geometry -> [CardFile] -> [DcimFolder] -> Either String B.ByteString
renderSettingsCard geometry files folders = do
  let unit = unitBytesOf geometry
      render contents = do
        file <- cardFile settingsFileName contents
        renderCard geometry (files ++ [file]) folders
  unless (unit >= slotBytes) (Left "an allocation unit is smaller than a settings slot")
  place <- placeOf =<< readExclusiveFile settingsFileName =<< render (B.replicate (2 * unit) 0)
  render (contentsAt unit (placeSlots place))

-- | The place of a prepared card's settings file, whose slots are still empty.
readSettingsPlace :: B.ByteString -> Either String SettingsPlace
readSettingsPlace bytes = do
  file <- readExclusiveFile settingsFileName bytes
  place <- placeOf file
  unless (exclusiveContents file == contentsAt (B.length (exclusiveContents file) `div` 2) (placeSlots place))
    (Left "xm1set.bin does not hold two empty slots for its own place")
  pure place

placeOf :: ExclusiveFile -> Either String SettingsPlace
placeOf file = do
  let (first, second) = exclusiveUnits file
      (cluster, next) = exclusiveClusters file
      (directory, entry) = exclusiveEntry file
  unless (next == cluster + 1) (Left "xm1set.bin's allocation units are not neighbours")
  SettingsPlace <$> word directory <*> word entry <*> word cluster <*> word (fromIntegral (B.length (exclusiveContents file)))
    <*> word (exclusiveFatSector file) <*> ((,) <$> word (slotFirstSector first) <*> word (slotFirstSector second))
  where
    word :: Word64 -> Either String Word32
    word value
      | value <= fromIntegral (maxBound :: Word32) = Right (fromIntegral value)
      | otherwise = Left "the card has more sectors than a 32-bit address reaches"
