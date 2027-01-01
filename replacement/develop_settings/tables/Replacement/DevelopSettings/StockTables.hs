-- | The tables that development reads from the owner's firmware.
module Replacement.DevelopSettings.StockTables
  ( Address (..)
  , Image (..)
  , Table (..)
  , parseTables
  , readTables
  ) where

import Control.Monad (unless, zipWithM_)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (isHexDigit, isUpper)
import Data.List (find)
import Data.Word (Word32)
import qualified Emulation.Sha256 as SHA
import Numeric (readHex, showHex)

newtype Address = Address Word32 deriving (Eq, Ord)

instance Show Address where
  show (Address value) = "0x" ++ showHex value ""

data Image = Image {imageBase :: Address, imageBytes :: B.ByteString}

-- | From `tableStart` up to `tableEnd`.
data Table = Table {tableStart :: Address, tableEnd :: Address, tableDigest :: Digest} deriving (Eq, Show)

newtype Digest = Digest String deriving (Eq, Show)

-- | Reads the list: rising, without overlap, below a header line.
parseTables :: B.ByteString -> Either String [Table]
parseTables text = case C.lines text of
  header : rows | C.split '\t' header == map C.pack ["start", "end", "sha256", "reader", "content"], not (null rows) -> do
    tables <- mapM (parseRow . map C.unpack . C.split '\t') rows
    zipWithM_ (\one next -> unless (tableEnd one <= tableStart next) (Left ("the table at " ++ show (tableStart next) ++ " overlaps the one before"))) tables (drop 1 tables)
    pure tables
  _ -> Left "not a list of stock tables"

parseRow :: [String] -> Either String Table
parseRow [start, end, digest, _, _] = do
  table <- Table <$> address start <*> address end <*> parseDigest digest
  unless (tableStart table < tableEnd table) (Left ("the table at " ++ start ++ " is empty"))
  pure table
parseRow row = Left ("not a table row: " ++ unwords row)

address :: String -> Either String Address
address ('0' : 'x' : digits) | length digits <= 8, [(value, "")] <- readHex digits = Right (Address value)
address text = Left ("not an address: " ++ text)

parseDigest :: String -> Either String Digest
parseDigest text
  | length text == 64, all (\c -> isHexDigit c && not (isUpper c)) text = Right (Digest text)
  | otherwise = Left ("not a SHA-256: " ++ text)

-- | The bytes of every table, or the first table that is not the known one.
readTables :: [Image] -> [Table] -> Either String [(Table, B.ByteString)]
readTables images = mapM $ \table -> do
  let Address start = tableStart table
      Address end = tableEnd table
      holds (Image (Address base) bytes) = base <= start && toInteger end <= toInteger base + toInteger (B.length bytes)
  Image (Address base) bytes <- maybe (Left ("no image holds the table at " ++ show (tableStart table))) Right (find holds images)
  let body = B.take (fromIntegral (end - start)) (B.drop (fromIntegral (start - base)) bytes)
  unless (Digest (SHA.sha256Hex (SHA.sha256 body)) == tableDigest table) (Left ("unknown content in the table at " ++ show (tableStart table)))
  pure (table, body)
