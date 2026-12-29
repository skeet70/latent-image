-- | The startup journal's row table (`xm1_trace_wire::journal_rows`). The stager writes it for the counter pages an
-- image's stage manifests name and, on request, the stock exception words; the decoder splits an STB2 block's rows
-- back into each group's words with the same catalog.
module JournalTable
  ( Page (..), catalog, stagedPages, exceptionWords, pageWordCount, uncached
  , RowLayout (..), Row (..), Table (..), buildTable, rowsBudget
  , PageRows (..), splitRows
  ) where

import Control.Monad (unless)
import Data.Bits (setBit, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as BL
import Data.List (nub, sortOn)
import Data.Word (Word32)

-- | A group of rows: a counter page a stage manifest names (its start, extent and staged magic) or a fixed set of
-- stock words (start, extent and magic 0), the spans (offset from the start, bytes) the table copies in copy order,
-- and the mask that turns a span's address into the address the file service reads.
data Page = Page
  { pageName :: String, pageStart, pageBytes, pageMagic :: Word32, pageSpans :: [(Word32, Word32)], pageRead :: Word32 }

-- | `xm1_trace_wire::journal_rows::ALIAS`.
uncached :: Word32
uncached = 0x40000000

-- | Groups in table order; a group's index is its bit in the table's group word. New groups go at the end.
catalog :: [Page]
catalog =
  -- K2 `queue_progress`: the magic, then domain A's and domain B's eight summary words.
  [ Page "queue" 0xb18000 0x810 0x31475051 [(0x000, 4), (0x3d8, 32), (0x7d8, 32)] uncached
  -- K3 `semaphore_progress`: the magic, then domain A's and domain B's eight summary words.
  , Page "semaphore" 0xb1a000 0x920 0x31475053 [(0x000, 4), (0x4e8, 32), (0x8f8, 32)] uncached
  -- K4 `flag_progress`: the magic, domain A's ten summary words and domain B's first four, then the named rows.
  , Page "flag" 0xb1e000 0x880 0x31475046 [(0x000, 4), (0x008, 56), (0x058, 48)] uncached
  -- K5 `helper_progress`: the magic, the first thirteen summary words, then the gate-task rows.
  , Page "helper" 0xb20000 0xec 0x31475048 [(0x000, 4), (0x00c, 52), (0x044, 40)] uncached
  -- K6 `own_first_progress`: the magic, then the build id and the three core-0 call counts.
  , Page "own_first" 0xb20100 0x20 0x3150464f [(0x000, 4), (0x004, 16)] uncached
  -- K7a `task_progress`: the magic, the build id, the gate-task rows and the four wake and sleep counts.
  , Page "task_services" 0xb20200 0xc0 0x31504b54 [(0x000, 0x6c)] uncached
  , exceptionWords
  -- K7b `lifecycle_progress`: the magic and build id, `LAST` (the stall span), then the 25 outcome counts and `OTHER`.
  , Page "lifecycle" 0xb20300 0x100 0x3150434c [(0x000, 0x08), (0x008, 0x04), (0x010, 0x68)] uncached
  -- K8 `cyclic_progress`: the magic, the call bytes, the expiries of slots without a row and the control count.
  , Page "cyclic" 0xb20500 0x84 0x31505943 [(0x000, 4), (0x008, 4), (0x00c, 4), (0x080, 4)] uncached
  -- The core-1 region passenger's settled record head: done word, tick, CP14 identity and CRC32. It has no staged
  -- magic; core 1 writes the done word.
  , Page "core1_regions" 0xa5afc0 0x130 0 [(0x080, 16)] uncached
  -- Witness core 0's block: the magic, the lamp store count, the trigger bits and the diagnostic stream word at the arm.
  , Page "witness" 0xb20600 0x100 0x314e5457 [(0x000, 4), (0x01c, 4), (0x038, 4), (0x044, 4)] uncached
  -- K7c `task_record_progress`: the whole page, from the magic and build id through the difference bytes.
  , Page "task_records" 0xb20400 0x20 0x31505254 [(0x000, 0x20)] uncached
  -- K9 `scheduler_progress`: the magic and build id, `LAST` (the stall span), then the 15 outcome counts and `OTHER`.
  , Page "scheduler" 0xb20b00 0x50 0x31504353 [(0x000, 0x08), (0x008, 0x04), (0x010, 0x40)] uncached
  -- K10 `dispatch_progress`: the magic and build id, `LAST` (the stall span's first word) and `CONTROL`, then the ten
  -- route counts.
  , Page "dispatch" 0xb20a00 0x100 0x31505344 [(0x000, 0x08), (0x008, 0x08), (0x010, 0x28)] uncached ]

-- | Domain A's VFP owner word through its cached address (core 0 writes it through the write-back cache), then the
-- exception-record class words of domains A and B through the uncached alias.
exceptionWords :: Page
exceptionWords = Page "exception_words" 0 0 0 [(0x0004dad4, 4), (0x4004f118, 4), (0x400df0d8, 4)] 0

-- | The catalog's counter pages, which stage manifests name.
stagedPages :: [Page]
stagedPages = filter ((/= 0) . pageMagic) catalog

pageWordCount :: Page -> Int
pageWordCount page = fromIntegral (sum (map snd (pageSpans page))) `div` 4

-- | What the linked file service declares: the table page (`XM1_JOURNAL_TABLE`, `XM1_JOURNAL_FIRST_ROW`,
-- `XM1_JOURNAL_TABLE_END`), the slot bytes rows fill (`XM1_JOURNAL_ROWS`, `XM1_JOURNAL_ROWS_END`) and the copier's
-- windows (`XM1_JOURNAL_WINDOWS`).
data RowLayout = RowLayout
  { layoutTable, layoutFirstRow, layoutTableEnd, layoutRows, layoutRowsEnd :: Word32, layoutWindows :: [(Word32, Word32)] }

data Row = Row { rowAddress, rowLength :: Word32 } deriving (Eq, Show)

-- | The bytes the stager writes at `layoutTable`: the group word, then the rows from `layoutFirstRow` and the zero
-- row. The first row copies the group word.
data Table = Table { tableGroups :: Word32, tableRows :: [Row], tableBytes :: B.ByteString }

-- | The bytes a table's rows fill, and the bytes the state block holds for them.
rowsBudget :: RowLayout -> [Row] -> (Word32, Word32)
rowsBudget layout rows = (sum (map rowLength rows), layoutRowsEnd layout - layoutRows layout)

-- | The table for @pages@ (each a catalog page), then @controls@, rows the control stages add without the window
-- check.
buildTable :: RowLayout -> [Page] -> [Row] -> Either String Table
buildTable layout pages controls = do
  indexed <- mapM (\page -> case [index | (index, known) <- zip [0 :: Int ..] catalog, pageName known == pageName page] of
    [index] -> Right (index, page)
    _ -> Left ("the table's page " ++ pageName page ++ " is not in the catalog")) pages
  let ordered = map snd (sortOn fst indexed)
      groups = foldl setBit 0 (map fst indexed)
      groupRow = Row (uncached .|. layoutTable layout) 4
      pageRows = groupRow : [Row (pageRead page .|. (pageStart page + offset)) bytes | page <- ordered, (offset, bytes) <- pageSpans page]
      rows = pageRows ++ controls
      (used, space) = rowsBudget layout rows
      inside (Row address bytes) = (address .|. bytes) .&. 3 == 0 && any
        (\(low, high) -> low <= address && toInteger address + toInteger bytes <= toInteger high) (layoutWindows layout)
      encoded = BL.toStrict (BB.toLazyByteString (BB.word32LE groups
        <> mconcat [BB.word32LE address <> BB.word32LE bytes | Row address bytes <- rows ++ [Row 0 0]]))
  unless (length (nub (map fst indexed)) == length indexed) (Left "the table names a page twice")
  unless (layoutFirstRow layout == layoutTable layout + 4) (Left "the file service's first row does not follow the group word")
  unless (all inside pageRows) (Left "a page row leaves the file service's windows")
  unless (used <= space) (Left ("the table's rows fill " ++ show used ++ " bytes; the state block holds " ++ show space))
  unless (toInteger (layoutTable layout) + toInteger (B.length encoded) <= toInteger (layoutTableEnd layout))
    (Left "the table leaves its page")
  pure (Table groups rows encoded)

-- | One catalog page's words from an STB2 block's rows: in the table when its group bit is set, 0 otherwise.
data PageRows = PageRows { rowsPage :: Page, rowsInTable :: Bool, rowsWords :: [Word32] }

-- | Splits the words from `state::ROWS` by the group word they start with.
splitRows :: [Word32] -> (Word32, [PageRows])
splitRows [] = (0, [PageRows page False (replicate (pageWordCount page) 0) | page <- catalog])
splitRows (groups : rest) = (groups, go 0 catalog rest)
  where
    go _ [] _ = []
    go index (page : pages) words_
      | testBit groups index =
          let (mine, others) = splitAt (pageWordCount page) words_
          in PageRows page True (take (pageWordCount page) (mine ++ repeat 0)) : go (index + 1) pages others
      | otherwise = PageRows page False (replicate (pageWordCount page) 0) : go (index + 1) pages words_
