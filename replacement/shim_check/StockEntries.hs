{-# LANGUAGE OverloadedStrings #-}
-- | The verified stock entries the shim gate admits: every stock code address a linked image
-- references or a row declares, each the start of its x70view function-range row with the row's
-- bytes in the pinned stock images, and the stock words of the declared code exceptions. The file is
-- generated from the private images by `stock-entries`; shim-check reads only the file.
module StockEntries
  ( StockEntries (..)
  , Source (..)
  , CodeRange (..)
  , Entry (..)
  , codeIndex
  , inCode
  , render
  , hexWord
  , hexValue
  ) where

import Control.Monad (unless)
import Data.Aeson
import Data.Aeson.Types (Parser)
import qualified Data.ByteString.Lazy.Char8 as L
import qualified Data.Map.Strict as M
import Data.Text (unpack)
import Data.Word (Word32)
import Numeric (readHex, showHex)

data Source = Source {sourcePath :: String, sourceBase :: Word32, sourceSha256 :: String} deriving (Eq, Show)
data CodeRange = CodeRange {rangeSection :: String, rangeStart :: Word32, rangeEnd :: Word32} deriving (Eq, Show)
-- | A function entry: its range row's name and C status at the decomp commit, the row's extent and
-- sha256 (equal to the pinned bytes), and the stack argument words the function's bytes read.
data Entry = Entry {entryAddress :: Word32, entryName :: String, entryC :: String, entrySize :: Word32, entrySha256 :: String, entryStackWords :: Int} deriving (Eq, Show)
data StockEntries = StockEntries
  { entriesGenerator :: String, entriesDecompCommit :: String, entriesSources :: [Source]
  , entriesCodeRanges :: [CodeRange], entriesEntries :: [Entry], entriesWords :: [(Word32,Word32)] } deriving (Eq, Show)

-- | The code ranges by start, each to its end; the ranges are disjoint.
codeIndex :: StockEntries -> M.Map Word32 Word32
codeIndex stock = M.fromList [(rangeStart r,rangeEnd r) | r <- entriesCodeRanges stock]

inCode :: M.Map Word32 Word32 -> Word32 -> Bool
inCode index address = maybe False ((address <) . snd) (M.lookupLE address index)

hexWord :: Word32 -> String
hexWord value = "0x" ++ let digits = showHex value "" in replicate (8 - length digits) '0' ++ digits

hexValue :: Value -> Parser Word32
hexValue = withText "hex word" $ \text -> case unpack text of
  '0':'x':digits | length digits == 8, [(value,"")] <- readHex digits -> pure value
  _ -> fail "a word is 0x and eight hex digits"

instance FromJSON StockEntries where
  parseJSON = withObject "stock entries" $ \o -> do
    provenance <- o .: "provenance"
    schema <- o .: "schema" :: Parser Int
    unless (schema == 1) (fail "unsupported stock entries schema")
    StockEntries <$> provenance .: "generator" <*> provenance .: "decomp_commit" <*> (mapM source =<< provenance .: "images")
      <*> (mapM range =<< o .: "code_ranges") <*> (mapM entry =<< o .: "entries") <*> (mapM word =<< o .: "words")
    where
      source = withObject "source" $ \s -> Source <$> s .: "path" <*> (s .: "base" >>= hexValue) <*> s .: "sha256"
      range = withObject "code range" $ \r -> CodeRange <$> r .: "section" <*> (r .: "start" >>= hexValue) <*> (r .: "end" >>= hexValue)
      entry = withObject "entry" $ \e -> Entry <$> (e .: "address" >>= hexValue) <*> e .: "name" <*> e .: "c" <*> (e .: "size" >>= hexValue) <*> e .: "sha256" <*> e .: "stack_words"
      word = withObject "word" $ \w -> (,) <$> (w .: "address" >>= hexValue) <*> (w .: "word" >>= hexValue)

-- | One line per code range, entry and word, so a regeneration diff names what moved.
render :: StockEntries -> L.ByteString
render stock = L.unlines $
  [ "{\"schema\": 1,"
  , " \"provenance\": " <> encode (object ["generator" .= entriesGenerator stock, "decomp_commit" .= entriesDecompCommit stock, "images" .= [object ["path" .= sourcePath s, "base" .= hexWord (sourceBase s), "sha256" .= sourceSha256 s] | s <- entriesSources stock]]) <> ","
  , " \"code_ranges\": [" ] ++ list [encode (object ["section" .= rangeSection r, "start" .= hexWord (rangeStart r), "end" .= hexWord (rangeEnd r)]) | r <- entriesCodeRanges stock] ++
  [ " ],", " \"entries\": [" ] ++ list [encode (object ["address" .= hexWord (entryAddress e), "name" .= entryName e, "c" .= entryC e, "size" .= hexWord (entrySize e), "sha256" .= entrySha256 e, "stack_words" .= entryStackWords e]) | e <- entriesEntries stock] ++
  [ " ],", " \"words\": [" ] ++ list [encode (object ["address" .= hexWord a, "word" .= hexWord w]) | (a,w) <- entriesWords stock] ++
  [ " ]}" ]
  where list rows = [L.pack "  " <> row <> (if last' then "" else ",") | (row,last') <- zip rows (map (== length rows) [1 ..])]
