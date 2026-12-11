{-# LANGUAGE OverloadedStrings #-}
-- | The session stop rule's expected sets: from a decoded emulator capture of one route stop, the
-- refusal sites (budgeted guards, storage untrusted, halts, exceptions and the other refusal kinds
-- of the refusal area) that fired per core with their counts, the general heap's break, and the
-- trace's rejected normal-operation calls (expected zero); and the checks of a decoded body capture
-- against them. A site outside the set, a full refusal area, a core whose rejected count exceeds
-- the expected one at any stop, or a break more than one heap increment above the emulator's is
-- UNEXPECTED; a site in the set that fired more often than expected is reported with both counts.
-- The FIFO-control guard (`fifoControlSite`) is an optional member at every stop with no count
-- limit: it is never an expected site and never unexpected. An entry may merge the captures of
-- several scenario inputs (`mergeLabelled`, e.g. the charger's charge done or not done): each
-- site then allows a range of counts under every label (the capture's count, or a row's range
-- bounded by the code), a count outside every label's range is UNEXPECTED, and a body count is
-- matched to the labels whose range holds it (`checkMatches`). Each site fixes the callers and
-- descriptors of the records the emulator kept (`siteFixed`): a kept body record with another is
-- UNEXPECTED; beyond the kept records only the counter speaks. Two reads of one stop with no key
-- between them must count every guard site equally (`sameStopChanges`): refusals come with
-- events, not with time; sites that carry rows apart. A site with rows (`Row`, e.g. the charger
-- guard 0x0396) is held per interval between consecutive reads instead (`intervalChecks`): the
-- charge label each read names from stock's strobe state picks the row, which bounds the count
-- per event sequence between the stops, per period of read clock, once more for leaving the
-- label, and once more when the first read shows the restart still pending; its cumulative range
-- is checked at the first read only.
module Replacement.Trace.Expect
  ( Expected (..), ExpectedSite (..), Range (..), Row (..), Fired (..), GuardCheck (..), HeapRow (..)
  , firedSites, rejectedCalls, expectFrom, renderExpected, parseExpected, mergeExpected, mergeLabelled, selectExpected
  , rowFromText, recordFixed, sameStopChanges, intervalChecks, checkGuards, guardUnexpected, withGuardCheck
  , heapIncrement, checkHeap, withHeapCheck
  ) where

import Control.Monad (forM, forM_, when)
import Data.Aeson (FromJSON (..), ToJSON (..), Value (..), eitherDecodeStrict', encode, object, withObject, (.:), (.:?), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser, parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (find, intercalate, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, listToMaybe, mapMaybe)
import qualified Data.Text as T
import qualified Data.Vector as V
import Numeric (readHex, showHex)
import Replacement.Trace.Decode (fifoControlSite)

-- | The counts one scenario input allows a site: every count from `rangeMin` to `rangeMax`.
data Range = Range { rangeLabel :: String, rangeMin, rangeMax :: Integer }
  deriving (Eq, Show)

-- | Site `rowSite`'s refusals between two reads while charge label `rowLabel` holds (the label the
-- decoder names from stock's strobe state at each read; a bound from the code): `rowMin` ..
-- `rowMax` per event sequence between the two stops (`expectedEvents`), and with no event at most
-- `rowPeriod` (count, seconds) per period of the read clock (count once per interval when the
-- clock is emulated or absent), `rowLeaving` more once when the interval ends under another label,
-- and `rowPending` (strobe state, count) more when the interval's first read shows that state.
data Row = Row
  { rowSite, rowLabel :: String, rowMin, rowMax :: Integer, rowPeriod :: Maybe (Integer, Integer), rowLeaving :: Integer, rowPending :: Maybe (Integer, Integer) }
  deriving (Eq, Show)

rowJson :: Row -> Value
rowJson r = object
  [ "site" .= rowSite r, "label" .= rowLabel r, "per_event" .= object ["min" .= rowMin r, "max" .= rowMax r]
  , "period" .= fmap (\(n, s) -> object ["count" .= n, "seconds" .= s]) (rowPeriod r)
  , "leaving" .= rowLeaving r
  , "pending" .= fmap (\(st, n) -> object ["strobe_state" .= st, "count" .= n]) (rowPending r) ]

parseRow :: Value -> Parser Row
parseRow = withObject "row" $ \o -> do
  perEvent <- o .: "per_event"
  period <- o .:? "period" >>= traverse (withObject "period" (\p -> (,) <$> p .: "count" <*> p .: "seconds"))
  pending <- o .:? "pending" >>= traverse (withObject "pending" (\p -> (,) <$> p .: "strobe_state" <*> p .: "count"))
  Row <$> o .: "site" <*> o .: "label" <*> (withObject "per event" (.: "min") perEvent) <*> (withObject "per event" (.: "max") perEvent)
    <*> pure period <*> (fromMaybe 0 <$> o .:? "leaving") <*> pure pending

-- | `expect --row` under label `label`: `SITE=MIN..MAX` per event sequence, then optionally
-- `,per=N/SECONDS`, `,leaving=N` and `,pending=STATE+N`.
rowFromText :: String -> String -> Either String Row
rowFromText label text = case break (== '=') text of
  (site@(_ : _), '=' : rest) -> do
    let (range, options) = break (== ',') rest
    (lo, hi) <- pair ".." range
    when (lo < 0 || hi < lo) (Left ("row " ++ text ++ ": the per-event range is empty"))
    foldr (=<<) (Right (Row site label lo hi Nothing 0 Nothing)) (map option (splitComma (drop 1 options)))
  _ -> Left ("row " ++ text ++ ": not SITE=MIN..MAX[,per=N/SECONDS][,leaving=N][,pending=STATE+N]")
  where
    option o r = case break (== '=') o of
      ("per", '=' : v) -> do
        (n, s) <- pair "/" v
        when (n < 0 || s <= 0) (Left ("row " ++ text ++ ": per needs a count and a positive period"))
        Right r { rowPeriod = Just (n, s) }
      ("leaving", '=' : v) | [(n, "")] <- reads v, n >= 0 -> Right r { rowLeaving = n }
      ("pending", '=' : v) -> do
        (st, n) <- pair "+" v
        Right r { rowPending = Just (st, n) }
      _ -> Left ("row " ++ text ++ ": unknown option " ++ o)
    pair sep v = case [ (a, b) | i <- [0 .. length v], take (length sep) (drop i v) == sep
                      , [(a, "")] <- [reads (take i v)], [(b, "")] <- [reads (drop (i + length sep) v)] ] of
      found : _ -> Right found
      [] -> Left ("row " ++ text ++ ": " ++ v ++ " is not two numbers joined by " ++ sep)
    splitComma s = case break (== ',') s of
      ("", []) -> []
      (a, _ : rest) -> a : splitComma rest
      (a, []) -> [a]

-- | One site that fired on one core: its site word as the decoder prints it, whether it is the
-- exception records' entry (site 0), and its count (the site's counter, the exception count, or the
-- records the area kept when neither exists). `siteAllowed`: in a labelled entry, the range each
-- scenario input allows (0..0 where that input's capture did not fire it); `siteCount` is the
-- largest count any allows. `siteFixed`: the (record kind, second word) of every retained-enter
-- (its caller's return address) and persist-refused (its descriptor) record the emulator kept.
data ExpectedSite = ExpectedSite
  { siteCore :: Int, siteName :: String, siteExceptions :: Bool, siteCount :: Integer, siteAllowed :: [Range], siteFixed :: [(String, Integer)] }
  deriving (Eq, Show)

-- | `expectedHeapBreak`: the general heap's break word (0x00829a08) the emulator read at this stop
-- (a labelled entry: the highest of its inputs'). `expectedRejected`: each core's trace `rejected`
-- count allowed at any stop; `expect` records 0. `expectedLabels`: the scenario inputs a labelled
-- entry merges, each with its capture's heap break; empty for an entry from one capture.
-- `expectedEvents`: the event sequences (e.g. PLAY sequences) between the route's previous stop and
-- this one. `expectedRows`: the rows of each label (`Row`). `expectedNotes`: a note per label
-- (e.g. that its captures cover the route only partly).
data Expected = Expected
  { expectedRoute, expectedStop :: String, expectedSites :: [ExpectedSite], expectedHeapBreak :: Maybe Integer, expectedRejected :: Integer
  , expectedLabels :: [(String, Maybe Integer)], expectedEvents :: Integer, expectedRows :: [Row], expectedNotes :: [(String, String)] }
  deriving (Eq, Show)

instance ToJSON Expected where
  toJSON e = object
    ( [ "route" .= expectedRoute e, "stop" .= expectedStop e
      , "cores" .= [ object ["core" .= core, "sites" .= map siteJson sites]
                   | core <- nub (map siteCore (expectedSites e)), let sites = [s | s <- expectedSites e, siteCore s == core] ]
      , "heap_break" .= (hexWord <$> expectedHeapBreak e)
      , "rejected" .= expectedRejected e
      , "events" .= expectedEvents e ]
      ++ [ "labels" .= [object ["label" .= l, "heap_break" .= (hexWord <$> b)] | (l, b) <- expectedLabels e] | not (null (expectedLabels e)) ]
      ++ [ "rows" .= map rowJson (expectedRows e) | not (null (expectedRows e)) ]
      ++ [ "notes" .= [object ["label" .= l, "note" .= n] | (l, n) <- expectedNotes e] | not (null (expectedNotes e)) ] )
    where
      siteJson s = object
        ( [ "site" .= siteName s, "exceptions" .= siteExceptions s, "count" .= siteCount s
          , "fixed" .= [object ["kind" .= k, "word" .= hexWord w] | (k, w) <- siteFixed s] ]
          ++ ["allowed" .= map rangeJson (siteAllowed s) | not (null (siteAllowed s))] )

rangeJson :: Range -> Value
rangeJson r = object ["label" .= rangeLabel r, "min" .= rangeMin r, "max" .= rangeMax r]

rangeText :: Range -> String
rangeText r = show (rangeMin r) ++ ".." ++ show (rangeMax r) ++ " " ++ rangeLabel r

instance FromJSON Expected where
  parseJSON = withObject "expected stop" $ \o -> do
    cores <- o .: "cores" :: Parser [Value]
    sites <- fmap concat $ forM cores $ withObject "expected core" $ \c -> do
      core <- c .: "core"
      rows <- c .: "sites" :: Parser [Value]
      forM rows $ withObject "expected site" $ \s -> do
        allowed <- fromMaybe [] <$> (s .:? "allowed" :: Parser (Maybe [Value]))
        ranges <- forM allowed $ withObject "allowed range" $ \a -> Range <$> a .: "label" <*> a .: "min" <*> a .: "max"
        fixedRows <- s .: "fixed" :: Parser [Value]
        fixed <- forM fixedRows $ withObject "fixed record" $ \f -> (,) <$> f .: "kind" <*> (f .: "word" >>= hexValue)
        ExpectedSite core <$> s .: "site" <*> s .: "exceptions" <*> s .: "count" <*> pure ranges <*> pure fixed
    heap <- o .:? "heap_break" >>= traverse hexValue
    rejected <- fromMaybe 0 <$> o .:? "rejected"
    labelRows <- fromMaybe [] <$> (o .:? "labels" :: Parser (Maybe [Value]))
    labels <- forM labelRows $ withObject "label" $ \l -> (,) <$> l .: "label" <*> (l .:? "heap_break" >>= traverse hexValue)
    events <- fromMaybe 0 <$> o .:? "events"
    rowValues <- fromMaybe [] <$> (o .:? "rows" :: Parser (Maybe [Value]))
    rows <- mapM parseRow rowValues
    noteRows <- fromMaybe [] <$> (o .:? "notes" :: Parser (Maybe [Value]))
    notes <- forM noteRows $ withObject "note" $ \n -> (,) <$> n .: "label" <*> n .: "note"
    Expected <$> o .: "route" <*> o .: "stop" <*> pure sites <*> pure heap <*> pure rejected <*> pure labels <*> pure events <*> pure rows <*> pure notes

fifoSiteName :: String
fifoSiteName = "0x" ++ replicate (4 - length digits) '0' ++ digits where digits = showHex fifoControlSite ""
hexWord :: Integer -> String
hexWord value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

hexValue :: String -> Parser Integer
hexValue text = case text of
  '0' : 'x' : digits | [(n, "")] <- readHex digits -> pure n
  _ -> fail ("not a 0x number: " ++ text)

-- | The decoded capture's heap section: the break per stop (index, break) and the merged break.
heapBreaks :: Value -> Either String ([(Int, Maybe Integer)], Maybe Integer, Integer)
heapBreaks = parseEither $ withObject "decoded capture" $ \o -> do
  heap <- o .: "heap"
  base <- heap .: "image_base" >>= hexValue
  merged <- heap .:? "break" >>= traverse hexValue
  stops <- heap .: "stops" :: Parser [Value]
  rows <- forM stops $ withObject "heap stop" $ \s -> (,) <$> s .: "stop" <*> (s .:? "break" >>= traverse hexValue)
  pure (rows, merged, base)

-- | A site that fired in a decoded capture, with the records the refusal area kept for it and the
-- name the decoder gave it.
data Fired = Fired { firedSite :: ExpectedSite, firedRecords :: [Value], firedName :: Maybe String }

-- | The decoded capture's fired sites (its merged `refusals`, the latest stop's) and each core's
-- dropped count.
firedSites :: Value -> Either String ([Fired], [(Int, Integer)])
firedSites = parseEither $ withObject "decoded capture" $ \o -> do
  refusals <- o .: "refusals"
  sites <- refusals .: "sites" :: Parser [Value]
  cores <- refusals .: "cores" :: Parser [Value]
  coreRows <- forM cores $ withObject "refusal core" $ \c -> do
    core <- c .: "core"
    dropped <- c .:? "dropped"
    records <- c .: "records" :: Parser [Value]
    keyed <- forM records $ withObject "refusal record" $ \r -> do
      site <- r .: "site"
      kind <- r .: "kind"
      pure ((site, kind == ("exception" :: String)), Object r)
    pure (core, fromMaybe 0 dropped, keyed)
  fired <- fmap concat $ forM sites $ withObject "refusal site" $ \s -> do
    site <- s .: "site"
    exceptions <- s .: "exceptions"
    name <- s .:? "name"
    rows <- s .: "cores" :: Parser [Value]
    forM rows $ withObject "refusal site core" $ \c -> do
      core <- c .: "core"
      held <- c .: "records"
      count <- c .:? "count"
      let records = [r | (k, _, keyed) <- coreRows, k == core, (key, r) <- keyed, key == (site, exceptions)]
      pure (Fired (ExpectedSite core site exceptions (fromMaybe held count) [] []) records name)
  pure ([f | f <- fired, siteCount (firedSite f) > 0, siteName (firedSite f) /= fifoSiteName || siteExceptions (firedSite f)], [(core, dropped) | (core, dropped, _) <- coreRows])

-- | Each core's trace `rejected` count per stop of a decoded capture, (stop, core, count): the
-- larger of the stop's status and status re-read; stops without a status read are left out.
rejectedCalls :: Value -> Either String [(Int, Int, Integer)]
rejectedCalls = parseEither $ withObject "decoded capture" $ \o -> do
  stops <- o .: "stops" :: Parser [Value]
  fmap concat $ forM stops $ withObject "stop" $ \s -> do
    k <- s .: "stop"
    reads' <- mapM (\key -> fromMaybe [] <$> (s .:? key :: Parser (Maybe [Value]))) ["status", "status_again"]
    counts <- forM reads' $ \statuses -> forM statuses $ withObject "status" (.: "rejected")
    pure [ (k, core, maximum values)
         | (core, values) <- zip [0 ..] (transposeCounts counts), not (null values) ]
  where
    transposeCounts :: [[Integer]] -> [[Integer]]
    transposeCounts rows = [[row !! core | row <- rows, core < length row] | core <- [0 .. maximum (0 : map length rows) - 1]]

-- | The record kinds whose second word `siteFixed` fixes: retained-enter (the caller's return
-- address) and persist-refused (the offset, the charger's flash descriptor).
fixedKinds :: [String]
fixedKinds = ["retained-enter", "persist-refused"]

-- | A kept refusal record's (kind, second word) when its kind is one `siteFixed` fixes.
recordFixed :: Value -> Maybe (String, Integer)
recordFixed = either (const Nothing) id . parseEither (withObject "refusal record" $ \r -> do
  kind <- r .: "kind"
  ws <- r .: "words" :: Parser [String]
  case ws of
    [_, w] | kind `elem` fixedKinds -> Just . (,) kind <$> hexValue w
    _ -> pure Nothing)

fixedText :: (String, Integer) -> String
fixedText (kind, w) = kind ++ " " ++ hexWord w

-- | The expected set of route `route`, stop `stop`, from a decoded emulator capture: the sites
-- that fired with the callers and descriptors of their kept records, and the heap break, all as of
-- its latest stop, and no rejected calls.
expectFrom :: String -> String -> Value -> Either String Expected
expectFrom route stop decoded = do
  (fired, _) <- firedSites decoded
  (_, heap, _) <- heapBreaks decoded
  pure (Expected route stop (sortOn siteKey [(firedSite f) { siteFixed = nub (sort (mapMaybe recordFixed (firedRecords f))) } | f <- fired]) heap 0 [] 0 [] [])

siteKey :: ExpectedSite -> (Int, String, Bool)
siteKey s = (siteCore s, siteName s, siteExceptions s)

renderExpected :: [Expected] -> B.ByteString
renderExpected entries = L.toStrict (encode (object ["expected" .= entries])) <> "\n"

parseExpected :: B.ByteString -> Either String [Expected]
parseExpected bytes = eitherDecodeStrict' bytes >>= parseEither (withObject "expected sets" (.: "expected"))

-- | Adds `entry` to `entries`, replacing the entry of the same route and stop.
mergeExpected :: Expected -> [Expected] -> [Expected]
mergeExpected entry entries = [e | e <- entries, (expectedRoute e, expectedStop e) /= (expectedRoute entry, expectedStop entry)] ++ [entry]

-- | Adds `entry`, the expected set from the capture of scenario input `label` (one of the inputs
-- the body's state on the day leaves open, e.g. charge done or not done), to the labelled entry of
-- the same route and stop, replacing that label's earlier ranges, rows and note; an unlabelled
-- entry there is replaced. `rows` (site, min, max) give a site its range under this label (a bound
-- from the code rather than one capture's count); the capture's own count must lie in it, else this
-- refuses. Every other site allows exactly its count under this label, and 0..0 under a label whose
-- capture did not fire it (or that label's row range); its count is the largest any range allows.
-- The fixed records are the union of the inputs'; the heap break is the highest of the inputs'.
-- The entry's own `expectedRows` and `expectedNotes` become this label's; its events stand.
mergeLabelled :: String -> [(String, Integer, Integer)] -> Expected -> [Expected] -> Either String [Expected]
mergeLabelled label rows entry entries = do
  forM_ rows $ \(name, lo, hi) -> do
    when (lo < 0 || hi < lo) (Left ("range " ++ show lo ++ ".." ++ show hi ++ " for site " ++ name ++ " is empty"))
    forM_ (orZero [siteCount s | s <- expectedSites entry, siteName s == name]) $ \n ->
      when (n < lo || n > hi)
        (Left ("the " ++ label ++ " capture's own count " ++ show n ++ " of site " ++ name ++ " at stop " ++ expectedStop entry
                 ++ " is outside the row's range " ++ show lo ++ ".." ++ show hi))
  pure ([e | e <- entries, not (same e)] ++ [combined])
  where
    orZero counts = if null counts then [0] else counts
    same e = (expectedRoute e, expectedStop e) == (expectedRoute entry, expectedStop entry)
    kept = [e | e <- entries, same e, not (null (expectedLabels e))]
    priorLabels = [(l, b) | e <- kept, (l, b) <- expectedLabels e, l /= label]
    labels = priorLabels ++ [(label, expectedHeapBreak entry)]
    row name = listToMaybe [(lo, hi) | (n, lo, hi) <- rows, n == name]
    ranges = [((siteKey s, rangeLabel r), r) | e <- kept, s <- expectedSites e, r <- siteAllowed s, rangeLabel r /= label]
      ++ [((siteKey s, label), maybe (Range label (siteCount s) (siteCount s)) (uncurry (Range label)) (row (siteName s))) | s <- expectedSites entry]
    keys = sort (nub (map (fst . fst) ranges))
    absent k@(_, name, _) l = fromMaybe (if l == label then maybe (Range l 0 0) (uncurry (Range l)) (row name) else Range l 0 0) (lookup (k, l) ranges)
    fixedOf k = nub (sort [f | e <- kept ++ [entry], s <- expectedSites e, siteKey s == k, f <- siteFixed s])
    sites = [ ExpectedSite core name exceptions (maximum (map rangeMax allowed)) allowed (fixedOf k)
            | k@(core, name, exceptions) <- keys, let allowed = [absent k l | (l, _) <- labels] ]
    heaps = mapMaybe snd labels
    combined = entry
      { expectedSites = sites, expectedHeapBreak = if null heaps then Nothing else Just (maximum heaps), expectedLabels = labels
      , expectedRows = [r | e <- kept, r <- expectedRows e, rowLabel r /= label] ++ [r { rowLabel = label } | r <- expectedRows entry]
      , expectedNotes = [(l, n) | e <- kept, (l, n) <- expectedNotes e, l /= label] ++ [(label, n) | (_, n) <- expectedNotes entry] }

-- | The entry for stop `stop`, and route `route` when given; refuses none or several.
selectExpected :: String -> Maybe String -> [Expected] -> Either String Expected
selectExpected stop route entries = case [e | e <- entries, expectedStop e == stop, maybe True (== expectedRoute e) route] of
  [e] -> Right e
  [] -> Left ("the expected file has no stop " ++ stop ++ maybe "" (" on route " ++) route)
  _ -> Left ("the expected file has stop " ++ stop ++ " on several routes; name one with --route")

-- | One stop's read as the per-read rules need it: the counters it read, (core, index) to value
-- with the unlisted ones 0 (Nothing when it read none), stock's strobe state and the charge label
-- the decoder named from it, the counters' read clock (ns) and whether that clock is emulated.
data StopRead = StopRead { readCounters :: Maybe [((Int, Integer), Integer)], readState :: Maybe Integer, readLabel :: Maybe String, readClock :: Maybe Integer, readEmulated :: Bool }

-- | The decoded capture's budgeted sites (site, counter index) and each stop's read.
stopReads :: Value -> Either String ([(String, Integer)], [(Int, StopRead)])
stopReads = parseEither $ withObject "decoded capture" $ \o -> do
  budgeted <- o .: "budgeted_sites" :: Parser [Value]
  sites <- forM budgeted $ withObject "budgeted site" $ \b -> (,) <$> b .: "site" <*> b .: "counter"
  stops <- o .: "stops" :: Parser [Value]
  values <- forM stops $ withObject "stop" $ \s -> do
    k <- s .: "stop"
    counters <- fromMaybe [] <$> (s .:? "counters" :: Parser (Maybe [Value]))
    counted <- forM counters $ withObject "counter" $ \c -> (,) <$> ((,) <$> c .: "core" <*> c .: "index") <*> c .: "value"
    state <- s .:? "strobe_state"
    label <- s .:? "charge_label"
    clock <- s .:? "counters_clock_ns"
    emulated <- fromMaybe False <$> s .:? "emulated_clock"
    pure (k, StopRead (if null counted then Nothing else Just counted) state label clock emulated)
  pure (sites, values)

-- | The sites that carry rows in any of the named entries.
rowSitesOf :: [(Int, Expected)] -> [String]
rowSitesOf named = nub [rowSite r | (_, e) <- named, r <- expectedRows e]

-- | Every guard site's counter that differs between two reads of one stop with no key between
-- them: consecutive captures `names` gives the same stop name (e.g. the minimal plan, then the full
-- plan, at the end). Refusals come with events, not with time, so each is UNEXPECTED whatever the
-- site's range allows. Budgeted sites only (the FIFO-control guard and the sites in `skip`, those
-- the interval rule holds, apart); a capture whose counters were not read is skipped.
sameStopChanges :: [String] -> [(Int, String)] -> Value -> Either String [Value]
sameStopChanges skip names decoded = do
  (sites, values) <- stopReads decoded
  pure
    [ object [ "what" .= ("same-stop" :: String), "core" .= core, "site" .= site, "first_capture" .= k0, "second_capture" .= k1
             , "first_count" .= v0, "second_count" .= v1
             , "alert" .= ("site " ++ site ++ " on core " ++ show core ++ " counted " ++ show v0 ++ " at capture " ++ show k0 ++ " and " ++ show v1
                           ++ " at capture " ++ show k1 ++ ", two reads of one stop with no key between (refusals come with events, not with time)") ]
    | ((k0, name0), (k1, name1)) <- zip names (drop 1 names), name0 == name1
    , Just c0 <- [lookup k0 values >>= readCounters], Just c1 <- [lookup k1 values >>= readCounters]
    , (site, counter) <- sites, site /= fifoSiteName, site `notElem` skip
    , core <- nub [core | ((core, index), _) <- c0 ++ c1, index == counter]
    , let v0 = fromMaybe 0 (lookup (core, counter) c0); v1 = fromMaybe 0 (lookup (core, counter) c1)
    , v0 /= v1 ]

-- | The interval rule for the sites that carry rows, between each two consecutive named captures
-- (capture index, its route stop's entry): per core, the count's change against the bound the rows
-- give, as (within, line, record). The rows of a label are the latest a named entry up to the
-- interval's end gives (rows are bounds from the code, the same at every stop, and a label whose
-- captures cover the route only partly gives them where it has an entry). The events are the
-- later entry's (none between two reads of one stop). The label each read names picks the row: a
-- read without a strobe state, or one naming a label without a row, may be under any row, and the
-- bound is the largest those allow. With the first read's row `a` and the second's `b`: the same
-- label allows `rowMin a` .. `rowMax a` per event, `rowPeriod a` per period of the read clock
-- between the two counter reads (rounded up; one period's count when either clock is emulated or
-- absent), and `rowPending a` when the first read shows its state (or shows none); a change of
-- label allows the larger per-event and period bounds of the two, `a`'s pending count, and
-- `rowLeaving a` once.
intervalChecks :: [(Int, Expected)] -> Value -> Either String [(Bool, String, Value)]
intervalChecks named decoded = do
  (sites, values) <- stopReads decoded
  pure
    [ (within, line, record)
    | ((k0, e0), (k1, e1)) <- zip named (drop 1 named)
    , Just r0 <- [lookup k0 values], Just r1 <- [lookup k1 values], Just c0 <- [readCounters r0], Just c1 <- [readCounters r1]
    , site <- rowSitesOf named, Just counter <- [lookup site sites]
    , let rows = M.elems (M.fromList [(rowLabel r, r) | (k, e) <- named, k <= k1, r <- expectedRows e, rowSite r == site])
    , not (null rows)
    , core <- nub [core | ((core, index), _) <- c0 ++ c1, index == counter]
    , let v0 = fromMaybe 0 (lookup (core, counter) c0)
          v1 = fromMaybe 0 (lookup (core, counter) c1)
          delta = v1 - v0
          events = if expectedStop e0 == expectedStop e1 then 0 else expectedEvents e1
          clock = case (readClock r0, readClock r1) of
            (Just t0, Just t1) | not (readEmulated r0 || readEmulated r1) -> Just (t1 - t0)
            _ -> Nothing
          candidates label = maybe rows pure (label >>= \l -> find ((== l) . rowLabel) rows)
          period r = maybe 0 (\(n, seconds) -> n * maybe 1 (\t -> max 0 t `ceilDiv` (seconds * 1000000000)) clock) (rowPeriod r)
          pending r = maybe 0 (\(st, n) -> if maybe True (== st) (readState r0) then n else 0) (rowPending r)
          bound a b
            | rowLabel a == rowLabel b = (events * rowMin a, events * rowMax a + period a + pending a)
            | otherwise = (events * min (rowMin a) (rowMin b), events * max (rowMax a) (rowMax b) + max (period a) (period b) + pending a + rowLeaving a)
          bounds = [bound a b | a <- candidates (readLabel r0), b <- candidates (readLabel r1)]
          lo = minimum (map fst bounds)
          hi = maximum (map snd bounds)
          within = lo <= delta && delta <= hi
          labelText r = fromMaybe "no charge label" (readLabel r) ++ maybe "" (\st -> ", strobe state " ++ show st) (readState r)
          clockText = maybe "read clock emulated or absent: one period's count" (\t -> show (t `div` 1000000000) ++ " s of read clock") clock
          basis = show events ++ " event sequence(s), " ++ clockText
          line = "site " ++ site ++ " on core " ++ show core ++ ": capture " ++ show k0 ++ " (" ++ expectedStop e0 ++ "; " ++ labelText r0 ++ ") to capture "
            ++ show k1 ++ " (" ++ expectedStop e1 ++ "; " ++ labelText r1 ++ "): " ++ signed delta ++ ", allowed " ++ show lo ++ ".." ++ show hi ++ " (" ++ basis ++ ")"
          record = object
            [ "what" .= ("interval" :: String), "site" .= site, "core" .= core, "first_capture" .= k0, "second_capture" .= k1
            , "first_stop" .= expectedStop e0, "second_stop" .= expectedStop e1, "first_count" .= v0, "second_count" .= v1, "change" .= delta
            , "events" .= events, "first_label" .= readLabel r0, "second_label" .= readLabel r1, "first_strobe_state" .= readState r0
            , "interval_ns" .= clock, "allowed_min" .= lo, "allowed_max" .= hi, "within" .= within
            , "rows" .= [rowLabel r | r <- rows]
            , "alert" .= ("site " ++ site ++ " on core " ++ show core ++ " changed by " ++ signed delta ++ " from capture " ++ show k0 ++ " (" ++ expectedStop e0 ++ "; "
                          ++ labelText r0 ++ ") to capture " ++ show k1 ++ " (" ++ expectedStop e1 ++ "; " ++ labelText r1 ++ "), outside the allowed "
                          ++ show lo ++ ".." ++ show hi ++ " (" ++ basis ++ ")") ] ]
  where
    ceilDiv a b = (a + b - 1) `div` b
    signed n = (if n >= 0 then "+" else "") ++ show n

-- | `checkMatches`: for each expected site whose allowed ranges differ between scenario inputs, its
-- line ("<site> N: matches <label>") and record. `checkKept`: per fired site in the set, the
-- records kept and the count, the fixed callers and descriptors they were held to.
-- `checkIntervals`: each interval `intervalChecks` held, its line and record.
data GuardCheck = GuardCheck { checkUnexpected, checkOver, checkQuiet :: [Value], checkMatches :: [(String, Value)], checkKept :: [Value], checkIntervals :: [(String, Value)] }

guardUnexpected :: GuardCheck -> Bool
guardUnexpected = not . null . checkUnexpected

-- | Compares the sites that fired in a decoded capture with `expected`, the latest named capture's
-- set, and each core's rejected calls at every stop with the expected count. In a labelled entry a
-- count outside every scenario input's range is UNEXPECTED, and where the inputs allow different
-- ranges the count is matched to the labels whose range holds it; in an unlabelled one a count up
-- to the expected is in the set and a larger one is reported over expected. A kept record whose
-- caller or descriptor is not among the site's fixed ones is UNEXPECTED, and so is every change
-- `sameStopChanges` finds between named captures (capture index, its route stop's entry) of the
-- same stop. A site that carries rows is held by `intervalChecks` between the named captures, a
-- change outside its bound UNEXPECTED, and against its first named capture's set at that capture
-- (not the latest), its scenario lines left out when there are intervals.
checkGuards :: [(Int, Expected)] -> Expected -> Value -> Either String GuardCheck
checkGuards named expected decoded = do
  (fired, dropped) <- firedSites decoded
  rejected <- rejectedCalls decoded
  (budgeted, reads') <- stopReads decoded
  let rowSites = rowSitesOf named
  changes <- sameStopChanges rowSites [(k, expectedStop e) | (k, e) <- named] decoded
  intervals <- intervalChecks named decoded
  let key = siteKey
      labelled = not (null (expectedLabels expected))
      expectedOf s = lookup (key s) [(key e, e) | e <- expectedSites expected]
      holding e n = [rangeLabel r | r <- siteAllowed e, rangeMin r <= n, n <= rangeMax r]
      allowedText e = intercalate ", " (map rangeText (siteAllowed e))
      siteFields s = ["core" .= siteCore s, "site" .= siteName s, "exceptions" .= siteExceptions s]
      over' = [(k, core, n) | (k, core, n) <- rejected, n > expectedRejected expected]
      held s = not (siteExceptions s) && siteName s `elem` rowSites
      firstRead = case named of
        (k, e) : _ | not (null (expectedLabels e)), Just counted <- lookup k reads' >>= readCounters ->
          [ object (("what" .= ("outside-range" :: String)) : siteFields site'
                    ++ [ "count" .= n, "capture" .= k, "allowed" .= map rangeJson ranges
                       , "alert" .= ("site " ++ name ++ " on core " ++ show core ++ " counted " ++ show n ++ " at capture " ++ show k ++ " (" ++ expectedStop e
                                     ++ ", the first named read), outside every allowed range (" ++ intercalate ", " (map rangeText ranges) ++ ")") ])
          | name <- rowSites, Just counter <- [lookup name budgeted], ((core, index), n) <- counted, index == counter
          , let ranges = concat [siteAllowed s | s <- expectedSites e, siteCore s == core, siteName s == name, not (siteExceptions s)]
                site' = ExpectedSite core name False n ranges []
          , null [() | r <- ranges, rangeMin r <= n, n <= rangeMax r] ]
        _ -> []
      unexpected =
        [ object (("what" .= ("site" :: String)) : siteFields s ++ ["count" .= siteCount s, "records" .= firedRecords f])
        | f <- fired, let s = firedSite f, Nothing <- [expectedOf s] ]
        ++ [ object ["what" .= ("refusal-area-full" :: String), "core" .= core, "dropped" .= n] | (core, n) <- dropped, n > 0 ]
        ++ [ object ["what" .= ("rejected" :: String), "core" .= core, "count" .= maximum counts, "expected" .= expectedRejected expected, "first_stop" .= minimum stops]
           | core <- nub [core | (_, core, _) <- over'], let stops = [k | (k, c, _) <- over', c == core], let counts = [n | (_, c, n) <- over', c == core] ]
        ++ [ object (("what" .= ("outside-range" :: String)) : siteFields s
                     ++ [ "count" .= siteCount s, "allowed" .= map rangeJson (siteAllowed e)
                        , "alert" .= ("site " ++ siteName s ++ " on core " ++ show (siteCore s) ++ " fired " ++ show (siteCount s)
                                      ++ " time(s), outside every allowed range (" ++ allowedText e ++ ")") ])
           | labelled, f <- fired, let s = firedSite f, not (held s), Just e <- [expectedOf s], null (holding e (siteCount s)) ]
        ++ firstRead
        ++ [ object (("what" .= ("record" :: String)) : siteFields s
                     ++ [ "kind" .= kind, "word" .= hexWord w, "record" .= r, "fixed" .= map fixedText (siteFixed e)
                        , "alert" .= ("site " ++ siteName s ++ " on core " ++ show (siteCore s) ++ " kept a " ++ kind ++ " record with "
                                      ++ hexWord w ++ ", not among its fixed " ++ (if null (siteFixed e) then "none" else intercalate ", " (map fixedText (siteFixed e)))) ])
           | f <- fired, let s = firedSite f, Just e <- [expectedOf s], r <- firedRecords f, Just (kind, w) <- [recordFixed r], (kind, w) `notElem` siteFixed e ]
        ++ changes
        ++ [record | (False, _, record) <- intervals]
      over = [ object (siteFields s ++ ["count" .= siteCount s, "expected_count" .= siteCount e])
             | not labelled, f <- fired, let s = firedSite f, Just e <- [expectedOf s], siteCount s > siteCount e ]
      quiet = [object (siteFields e ++ ["expected_count" .= siteCount e]) | e <- expectedSites expected, key e `notElem` map (key . firedSite) fired]
      matches =
        [ ( described ++ " " ++ show count ++ ": "
              ++ (if null labels then "matches no scenario input (allowed " ++ allowedText e ++ ")" else "matches " ++ intercalate " and " labels)
          , object (siteFields e ++ ["count" .= count, "allowed" .= map rangeJson (siteAllowed e), "matches" .= labels]) )
        | e <- expectedSites expected, length (nub [(rangeMin r, rangeMax r) | r <- siteAllowed e]) > 1, not (held e && length named > 1)
        , let found = [f | f <- fired, key (firedSite f) == key e]
              count = maybe 0 (siteCount . firedSite) (listToMaybe found)
              labels = holding e count
              described = case listToMaybe found >>= firedName of
                Just name -> name ++ " (site " ++ siteName e ++ ", core " ++ show (siteCore e) ++ ")"
                Nothing -> "site " ++ siteName e ++ " on core " ++ show (siteCore e) ]
      kept =
        [ object (siteFields s ++ ["records" .= length (firedRecords f), "count" .= siteCount s, "fixed" .= map fixedText (siteFixed e)])
        | f <- fired, let s = firedSite f, Just e <- [expectedOf s] ]
  pure (GuardCheck unexpected over quiet matches kept [(line, record) | (_, line, record) <- intervals])

-- | The decoded document with `expected_guards` and an UNEXPECTED alert per unexpected entry.
withGuardCheck :: FilePath -> Expected -> GuardCheck -> Value -> Value
withGuardCheck file expected check (Object o) = Object (KM.insert "expected_guards" report (KM.insert "alerts" alerts o))
  where
    report = object
      [ "file" .= file, "route" .= expectedRoute expected, "stop" .= expectedStop expected
      , "verdict" .= (if guardUnexpected check then "unexpected" else "clean" :: String)
      , "unexpected" .= checkUnexpected check, "over_expected" .= checkOver check, "expected_not_fired" .= checkQuiet check
      , "labels" .= map fst (expectedLabels expected), "scenario_matches" .= map snd (checkMatches check), "scenario_lines" .= map fst (checkMatches check)
      , "kept_records" .= checkKept check
      , "events" .= expectedEvents expected, "rows" .= map rowJson (expectedRows expected)
      , "notes" .= [object ["label" .= l, "note" .= n] | (l, n) <- expectedNotes expected]
      , "intervals" .= map snd (checkIntervals check), "interval_lines" .= map fst (checkIntervals check)
      , "meaning" .= ("refusal sites that fired at this read against the emulator's set for this route and stop: a site outside it, a full refusal area, or a core whose trace rejected count (normal-operation calls dropped for out-of-range arguments) exceeds the expected count (0) at any stop is UNEXPECTED. Where the set merges scenario inputs (labels, e.g. charge done or not done), each allows a site a range of counts (a capture's count, or a range bounded by the code); a count outside every range is UNEXPECTED and scenario_matches names the inputs whose range holds it; in a set from one capture, over_expected sites fired more often than it did. kept_records: the refusal area keeps each site's first records per boot; their callers (retained-enter) and descriptors (persist-refused) must be among the site's fixed ones from the emulator's records, else UNEXPECTED; beyond the kept records only the counter speaks. Two reads of one stop with no key between them must count every guard site equally (same-stop): refusals come with events, not with time. A site with rows (the charger guard) is held per interval between consecutive named reads instead: the charge label each read names from stock's strobe state picks the row, which allows per event sequence between the stops (events), per period of read clock with no event (one period's count when the clock is emulated or absent), once more when the interval leaves the label, and once more when the interval's first read shows the restart still pending (its strobe state); a read without a strobe state may be under any row. A change outside the bound is UNEXPECTED (intervals, interval_lines); such a site's cumulative range is checked at the first named read only. Counts are each site's counter, the exception count, or the records the area kept. The FIFO-control guard (0x0397) is optional at every stop with no count limit, so it is never listed here" :: String) ]
    existing = case KM.lookup "alerts" o of Just (Array a) -> V.toList a; _ -> []
    alerts = Array (V.fromList (existing ++ map (toJSON . alertText) (checkUnexpected check)))
    alertText v = case v of
      Object u | Just (String a) <- KM.lookup "alert" u -> stopText ++ T.unpack a
      Object u | KM.lookup "what" u == Just "refusal-area-full" -> stopText ++ "REFUSAL AREA FULL on core " ++ shown (KM.lookup "core" u) ++ ", " ++ shown (KM.lookup "dropped" u) ++ " dropped"
      Object u | KM.lookup "what" u == Just "rejected" -> stopText ++ "core " ++ shown (KM.lookup "core" u) ++ " rejected " ++ shown (KM.lookup "count" u)
        ++ " normal-operation call(s) for out-of-range arguments (expected " ++ shown (KM.lookup "expected" u) ++ "), first at capture " ++ shown (KM.lookup "first_stop" u)
      Object u -> stopText ++ "site " ++ shown (KM.lookup "site" u) ++ " on core " ++ shown (KM.lookup "core" u) ++ " fired " ++ shown (KM.lookup "count" u) ++ " time(s)"
      _ -> stopText
    stopText = "UNEXPECTED at stop " ++ expectedStop expected ++ ": "
    shown (Just (String s)) = filter (/= '"') (show s)
    shown (Just (Number n)) = show (round n :: Integer)
    shown _ = "?"
withGuardCheck _ _ _ other = other

-- | The general heap's growth step: `rb_heap`/newlib extend the break in 0x1000-byte increments.
heapIncrement :: Integer
heapIncrement = 0x1000

-- | One stop's heap break beside the emulator's for its route stop; `heapRowAlert` when it is more
-- than one increment above.
data HeapRow = HeapRow { heapRowJson :: Value, heapRowAlert :: Maybe String }

-- | Each named stop (capture index, its expected entry) of a decoded capture against the
-- emulator's break for that route stop; the margin is the image base minus the break.
checkHeap :: [(Int, Expected)] -> Value -> Either String [HeapRow]
checkHeap named decoded = do
  (rows, _, base) <- heapBreaks decoded
  pure
    [ HeapRow (object
        [ "stop" .= k, "route_stop" .= expectedStop e, "break" .= (hexWord <$> brk), "margin" .= ((base -) <$> brk)
        , "expected_break" .= (hexWord <$> expectedHeapBreak e), "expected_margin" .= ((base -) <$> expectedHeapBreak e)
        , "above_expected" .= above, "unexpected" .= isJust' alert ])
        alert
    | (k, e) <- named
    , let brk = lookup k rows >>= id
          above = (-) <$> brk <*> expectedHeapBreak e
          alert = case (brk, expectedHeapBreak e, above) of
            (Just b, Just x, Just d) | d > heapIncrement ->
              Just ("UNEXPECTED at stop " ++ show k ++ " (" ++ expectedStop e ++ "): heap break " ++ hexWord b ++ " is " ++ show d ++ " B above the emulator's "
                ++ hexWord x ++ " (margin " ++ show (base - b) ++ " B against " ++ show (base - x) ++ " B), more than one 0x1000 increment; full plan once, then battery removal")
            _ -> Nothing ]
  where isJust' = maybe False (const True)

-- | The decoded document with `expected_heap` and an UNEXPECTED alert per stop over the limit.
withHeapCheck :: FilePath -> [HeapRow] -> Value -> Value
withHeapCheck file rows (Object o) = Object (KM.insert "expected_heap" report (KM.insert "alerts" alerts o))
  where
    report = object
      [ "file" .= file, "increment" .= heapIncrement, "stops" .= map heapRowJson rows
      , "verdict" .= (if any (maybe False (const True) . heapRowAlert) rows then "unexpected" else "clean" :: String)
      , "meaning" .= ("the general heap's break (word 0x00829a08) at each named stop beside the emulator's for that route stop; margin = image base - break; a break more than one 0x1000 increment above the emulator's is UNEXPECTED" :: String) ]
    existing = case KM.lookup "alerts" o of Just (Array a) -> V.toList a; _ -> []
    alerts = Array (V.fromList (existing ++ [toJSON a | Just a <- map heapRowAlert rows]))
withHeapCheck _ _ other = other
