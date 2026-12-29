{-# LANGUAGE OverloadedStrings #-}

-- | The helpers an image replaces, their stock extents and their named differences.
module Replacement.RuntimeHelpers.Contract
  ( Image (..)
  , imageName
  , imageBase
  , Contract (..)
  , Helper (..)
  , Extent (..)
  , extentBytes
  , Run (..)
  , runs
  , parseContract
  , overlay
  , replaceRuns
  , BranchWord (..)
  , interiorBranches
  ) where

import Control.Monad (foldM, unless)
import Data.Aeson (FromJSON (..), eitherDecodeStrict', withObject, (.!=), (.:), (.:?))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Bits (shiftL, shiftR, testBit, (.&.), (.|.))
import Data.Word (Word32)
import Numeric (readHex)

-- | A stock image that holds runtime helpers.
data Image = Image4 | LoaderA | LoaderB
  deriving (Bounded, Enum, Eq, Show)

imageName :: Image -> String
imageName image = case image of
  Image4 -> "image4-integer"
  LoaderA -> "loader-a"
  LoaderB -> "loader-b"

imageBase :: Image -> Word32
imageBase image = case image of
  Image4 -> 0x61c400
  LoaderA -> 0x40000
  LoaderB -> 0xd0000

data Extent = Extent {extentStart :: Word32, extentEnd :: Word32}
  deriving (Eq, Show)

extentBytes :: Extent -> Int
extentBytes (Extent start end) = fromIntegral (end - start)

data Helper = Helper
  { helperSymbol :: String
  , helperEntry :: Word32
  , -- | The entry's extent first.
    helperExtents :: [Extent]
  , -- | The registers that may end with another value, each with its difference's name.
    helperRegisters :: M.Map String String
  , -- | The difference that covers another store width or order.
    helperStores :: Maybe String
  }

data Contract = Contract
  { contractStock :: String
  , contractHelpers :: [Helper]
  }

-- | One linked run over whole stock extents.
data Run = Run {runName :: String, runExtent :: Extent}

runs :: Image -> [Run]
runs image = case image of
  Image4 ->
    [ Run "strings" (Extent 0x721b04 0x7223e4)
    , Run "strings16" (Extent 0x722954 0x722abc)
    , Run "divide32" (Extent 0x89aa90 0x89abd8)
    , Run "divide64" (Extent 0x89be8c 0x89c950)
    ]
  LoaderA -> [Run "memory" (Extent 0x43550 0x43604), Run "divide" (Extent 0x4d978 0x4da8c)]
  LoaderB -> [Run "memory" (Extent 0xd3550 0xd3604), Run "divide" (Extent 0xdd93c 0xdda50)]

newtype Address = Address Word32

instance FromJSON Address where
  parseJSON value = do
    text <- parseJSON value
    case text of
      '0' : 'x' : digits | [(address, "")] <- readHex digits -> pure (Address address)
      _ -> fail "address must be hexadecimal"

instance FromJSON Extent where
  parseJSON value = do
    (Address start, Address end) <- parseJSON value
    unless (start < end) (fail "extent is empty")
    pure (Extent start end)

instance FromJSON Helper where
  parseJSON = withObject "helper" $ \o -> do
    extents <- o .: "extents"
    case extents of
      [] -> fail "helper has no extent"
      Extent entry _ : _ -> Helper <$> o .: "symbol" <*> pure entry <*> pure extents <*> o .:? "registers" .!= M.empty <*> o .:? "stores"

parseContract :: Image -> B.ByteString -> Either String Contract
parseContract image bytes = do
  (names, contract) <- eitherDecodeStrict' bytes >>= \(Named names contract) -> pure (names, contract)
  let used = concatMap (\helper -> M.elems (helperRegisters helper) ++ maybe [] pure (helperStores helper)) (contractHelpers contract)
  unless (all (`M.member` names) used) (Left "a helper uses an unnamed difference")
  unless (all (`elem` used) (M.keys names)) (Left "a named difference has no helper")
  unless (all (\helper -> all inRun (helperExtents helper)) (contractHelpers contract)) (Left "a helper extent leaves the linked runs")
  pure contract
  where
    inRun (Extent start end) = any (\(Run _ (Extent low high)) -> low <= start && end <= high) (runs image)

data Named = Named (M.Map String String) Contract

instance FromJSON Named where
  parseJSON = withObject "contract" $ \o ->
    Named <$> o .: "differences" <*> (Contract <$> o .: "stock_sha256" <*> o .: "helpers")

-- | Each run's address, stock bytes and owned bytes, for a parent whose byte at offset @a@ loads at address @a@. The
-- parent must hold the image's stock bytes over every run.
replaceRuns :: Image -> B.ByteString -> B.ByteString -> [B.ByteString] -> Either String [(Word32, B.ByteString, B.ByteString)]
replaceRuns image stockImage parent owned = do
  unless (length owned == length (runs image)) (Left "the image lacks a linked run")
  mapM replace (zip (runs image) owned)
  where
    at offset count = B.take count . B.drop (fromIntegral offset)
    replace (Run name extent@(Extent start _), new) = do
      let count = extentBytes extent
          stock = at (start - imageBase image) count stockImage
      unless (B.length stock == count && at start count parent == stock) (Left ("the parent does not hold the stock bytes of " ++ imageName image ++ " in run " ++ name))
      unless (B.length new == count && new /= stock) (Left ("linked run " ++ name ++ " has another length or no change"))
      pure (start, stock, new)

-- | A word that decodes as an A32 branch: its address, itself and its target.
data BranchWord = BranchWord {branchAt :: Word32, branchWord :: Word32, branchTarget :: Word32}
  deriving (Eq, Show)

-- | The words outside the runs that would branch into a run anywhere but in A32 state at a helper's entry, for an
-- image whose byte at offset @a@ loads at address @a@.
interiorBranches :: Image -> Contract -> B.ByteString -> [BranchWord]
interiorBranches helpers contract image =
  [ BranchWord at word target
  | at <- [0, 4 .. fromIntegral (B.length image) - 4]
  , let top = B.index image (fromIntegral at + 3)
  , top .&. 0x0e == 0x0a
  , let word = wordAt at
        exchanges = top >= 0xf0
        displacement = (word .&. 0xffffff) `shiftL` 2 .|. (if testBit word 23 then 0xfc000000 else 0)
        target = at + 8 + displacement + (if exchanges then (word `shiftR` 23) .&. 2 else 0)
  , inRuns target, not (inRuns at), exchanges || target `notElem` entries ]
  where
    entries = map helperEntry (contractHelpers contract)
    inRuns address = any (\(Run _ (Extent low high)) -> low <= address && address < high) (runs helpers)
    wordAt at = sum [fromIntegral (B.index image (fromIntegral at + index)) `shiftL` (8 * index) | index <- [0 .. 3]]

-- | An image at @base@ with each piece written at its address.
overlay :: Word32 -> B.ByteString -> [(Word32, B.ByteString)] -> Either String B.ByteString
overlay base = foldM write
  where
    write image (address, bytes) = do
      let offset = fromIntegral (address - base)
      unless (address >= base && offset + B.length bytes <= B.length image) (Left "a piece leaves its image")
      pure (B.concat [B.take offset image, bytes, B.drop (offset + B.length bytes) image])
