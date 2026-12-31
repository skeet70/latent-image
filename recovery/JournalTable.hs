-- | The startup journal's row table (`xm1_trace_wire::journal_rows`). The stager writes it for the counter pages an
-- image's stage manifests name and, on request, the stock exception words; the decoder splits an STB2 block's rows
-- back into each group's words with the same catalog.
module JournalTable
  ( Page (..), catalog, currentGroups, exceptionWords, pageWordCount, uncached
  , appendGroup, regroup
  , RowLayout (..), Row (..), Table (..), buildTable, rowsBudget
  , PageRows (..), splitRows, pageWord, copies, pagePresent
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
  -- From KD2 on: the K2 to K8 and witness groups again without their magic, build id and control count, which replace
  -- the groups above in new tables.
  , Page "queue" 0xb18000 0x810 0x31475051 [(0x3d8, 32), (0x7d8, 32)] uncached
  , Page "semaphore" 0xb1a000 0x920 0x31475053 [(0x4e8, 32), (0x8f8, 32)] uncached
  , Page "flag" 0xb1e000 0x880 0x31475046 [(0x008, 56), (0x058, 48)] uncached
  , Page "helper" 0xb20000 0xec 0x31475048 [(0x00c, 52), (0x044, 40)] uncached
  , Page "own_first" 0xb20100 0x20 0x3150464f [(0x008, 12)] uncached
  , Page "task_services" 0xb20200 0xc0 0x31504b54 [(0x008, 0x64)] uncached
  , Page "lifecycle" 0xb20300 0x100 0x3150434c [(0x008, 0x04), (0x010, 0x68)] uncached
  , Page "cyclic" 0xb20500 0x84 0x31505943 [(0x008, 8)] uncached
  -- The lamp store count, the trigger bits, the word at the arm, then the longest wait of each bounded-spin site
  -- and the leaf's three checks of the IRQ entry.
  , Page "witness" 0xb20600 0x100 0x314e5457 [(0x01c, 4), (0x038, 4), (0x044, 4), (0x080, 24)] uncached
  -- K7c `task_record_progress`: the call counts through the difference bytes.
  , Page "task_records" 0xb20400 0x20 0x31505254 [(0x008, 0x18)] uncached
  -- K9 `scheduler_progress` and K10 `dispatch_progress`: `LAST`, the stall spans.
  , Page "scheduler" 0xb20b00 0x50 0x31504353 [(0x008, 0x04)] uncached
  , Page "dispatch" 0xb20a00 0x100 0x31505344 [(0x008, 0x04)] uncached
  -- `guard_progress`: the persistence guard's last refusal, then its count of backup-register writes asked for. Neither
  -- has a staged magic.
  , Page "guard" 0xb20bf8 8 0 [(0x000, 8)] uncached
  , Page "guard_requests" 0xadc004 4 0 [(0x000, 4)] uncached
  -- The start-up status `0x6a5aac` read.
  , Page "start_status" 0x89f824 4 0 [(0x000, 4)] uncached
  -- The runtime-helper check's word in witness core 0's block, both cores' halves. It has no staged magic; 0 is a check
  -- that did not run.
  , Page "helper_check" 0xb206b0 4 0 [(0x000, 4)] uncached
  -- `journal_area_progress`: which generations the card area has a copy of, and the failure that ended the copies. It has no staged magic.
  , Page "journal_copies" 0xb20c00 8 0 [(0x000, 8)] uncached
  -- `vector_progress` (KD4c): the switch's step, loader A's and B's stage, and core 0's returns into an IT block. It has no staged magic.
  , Page "vectors" 0xb206d4 16 0 [(0x000, 16)] uncached ]

-- | Domain A's VFP owner word through its cached address (core 0 writes it through the write-back cache), then the
-- exception-record class words of domains A and B through the uncached alias.
exceptionWords :: Page
exceptionWords = Page "exception_words" 0 0 0 [(0x0004dad4, 4), (0x4004f118, 4), (0x400df0d8, 4)] 0

-- | The groups new tables use: the last catalog entry of each name, in table order.
currentGroups :: [Page]
currentGroups = [page | (index, page) <- zip [0 :: Int ..] catalog, pageName page `notElem` map pageName (drop (index + 1) catalog)]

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
  indexed <- mapM (\page -> case [index | (index, known) <- zip [0 :: Int ..] catalog, pageName known == pageName page, pageSpans known == pageSpans page] of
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

-- | The words that add a one-row group, later in the catalog than those there, to a table already at @start@, given a reader of the
-- image's words. @space@ is what the state block holds for the rows.
appendGroup :: String -> Word32 -> Word32 -> Word32 -> (Word32 -> Word32) -> Either String [(Word32, Word32)]
appendGroup name start end space word = case [(index, page) | (index, page) <- zip [0 ..] catalog, pageName page == name] of
  [(index, page)] | [(offset, bytes)] <- pageSpans page -> do
    let groups = word start
        rows = takeWhile ((/= 0) . fst) [(word row, word (row + 4)) | row <- [start + 4, start + 12 .. end - 8]]
        at = start + 4 + 8 * fromIntegral (length rows)
        used = sum (map snd rows) + bytes
    unless (take 1 rows == [(uncached .|. start, 4)]) (Left "the image holds no journal table")
    unless (groups < setBit 0 index) (Left ("the table already names " ++ name ++ " or a later group"))
    unless (used <= space) (Left ("the table's rows would fill " ++ show used ++ " bytes; the state block holds " ++ show space))
    unless (at + 16 <= end && all ((== 0) . word) [at, at + 4 .. at + 12]) (Left "the table has no room for another row")
    pure [(start, setBit groups index), (at, pageRead page .|. (pageStart page + offset)), (at + 4, bytes)]
  _ -> Left (name ++ " is not a group of the catalog with one row")

-- | The table page's words after the groups @dropped@ left it and the groups @added@ joined, given a reader of the image's
-- words.
regroup :: RowLayout -> [String] -> [String] -> (Word32 -> Word32) -> Either String [(Word32, Word32)]
regroup layout dropped added word = do
  let start = layoutTable layout
      groups = word start
      held = [page | (index, page) <- zip [0 ..] catalog, testBit groups index]
      names = map pageName held
      lastOf name = [page | page <- currentGroups, pageName page == name]
  unless (word (start + 4) == uncached .|. start) (Left "the image holds no journal table")
  unless (all (`elem` names) dropped && not (any (`elem` names) added)) (Left "the table does not hold a group that is to leave, or holds one that is to join")
  unless (all ((== 1) . length . lastOf) added) (Left "a group that is to join is not in the catalog")
  table <- buildTable layout ([page | page <- held, pageName page `notElem` dropped] ++ concatMap lastOf added) []
  let bytes = tableBytes table <> B.replicate (fromIntegral (layoutTableEnd layout - start) - B.length (tableBytes table)) 0
  pure [(start + at, sum [fromIntegral (B.index bytes (fromIntegral at + i)) * 256 ^ i | i <- [0 .. 3 :: Int]]) | at <- [0, 4 .. fromIntegral (B.length bytes) - 4]]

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

-- | Whether the group's rows copy the word at a page offset.
copies :: PageRows -> Word32 -> Bool
copies rows offset = any (\(start, bytes) -> offset >= start && offset < start + bytes) (pageSpans (rowsPage rows))

-- | The word at a page offset, 0 when the group does not copy it.
pageWord :: PageRows -> Word32 -> Word32
pageWord rows offset = go (pageSpans (rowsPage rows)) (rowsWords rows)
  where
    go ((start, bytes) : spans) words_
      | offset >= start && offset < start + bytes = case drop (fromIntegral (offset - start) `div` 4) words_ of
          word : _ -> word
          [] -> 0
      | otherwise = go spans (drop (fromIntegral bytes `div` 4) words_)
    go [] _ = 0

-- | Whether the page's words are there: its magic reads back when the group copies it, else the group is in the table.
-- A table without magic rows does not tell an owned image from its stock-role twin; the slot header's build id does.
pagePresent :: PageRows -> Bool
pagePresent rows
  | copies rows 0 && pageMagic (rowsPage rows) /= 0 = pageWord rows 0 == pageMagic (rowsPage rows)
  | otherwise = rowsInTable rows
