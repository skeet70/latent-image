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
-- site then allows its count under every label, and a body count is matched to the labels it
-- equals (`checkMatches`).
module Replacement.Trace.Expect
  ( Expected (..), ExpectedSite (..), Fired (..), GuardCheck (..), HeapRow (..)
  , firedSites, rejectedCalls, expectFrom, renderExpected, parseExpected, mergeExpected, mergeLabelled, selectExpected
  , checkGuards, guardUnexpected, withGuardCheck
  , heapIncrement, checkHeap, withHeapCheck
  ) where

import Control.Monad (forM)
import Data.Aeson (FromJSON (..), ToJSON (..), Value (..), eitherDecodeStrict', encode, object, withObject, (.:), (.:?), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser, parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (intercalate, nub, sort, sortOn)
import Data.Maybe (fromMaybe, listToMaybe, mapMaybe)
import qualified Data.Vector as V
import Numeric (readHex, showHex)
import Replacement.Trace.Decode (fifoControlSite)

-- | One site that fired on one core: its site word as the decoder prints it, whether it is the
-- exception records' entry (site 0), and its count (the site's counter, the exception count, or the
-- records the area kept when neither exists). `siteAllowed`: in a labelled entry, the count under
-- each scenario input (0 where that input's capture did not fire it); `siteCount` is their largest.
data ExpectedSite = ExpectedSite { siteCore :: Int, siteName :: String, siteExceptions :: Bool, siteCount :: Integer, siteAllowed :: [(String, Integer)] }
  deriving (Eq, Show)

-- | `expectedHeapBreak`: the general heap's break word (0x00829a08) the emulator read at this stop
-- (a labelled entry: the highest of its inputs'). `expectedRejected`: each core's trace `rejected`
-- count allowed at any stop; `expect` records 0. `expectedLabels`: the scenario inputs a labelled
-- entry merges, each with its capture's heap break; empty for an entry from one capture.
data Expected = Expected
  { expectedRoute, expectedStop :: String, expectedSites :: [ExpectedSite], expectedHeapBreak :: Maybe Integer, expectedRejected :: Integer
  , expectedLabels :: [(String, Maybe Integer)] }
  deriving (Eq, Show)

instance ToJSON Expected where
  toJSON e = object
    ( [ "route" .= expectedRoute e, "stop" .= expectedStop e
      , "cores" .= [ object ["core" .= core, "sites" .= map siteJson sites]
                   | core <- nub (map siteCore (expectedSites e)), let sites = [s | s <- expectedSites e, siteCore s == core] ]
      , "heap_break" .= (hexWord <$> expectedHeapBreak e)
      , "rejected" .= expectedRejected e ]
      ++ [ "labels" .= [object ["label" .= l, "heap_break" .= (hexWord <$> b)] | (l, b) <- expectedLabels e] | not (null (expectedLabels e)) ] )
    where
      siteJson s = object
        ( ["site" .= siteName s, "exceptions" .= siteExceptions s, "count" .= siteCount s]
          ++ ["allowed" .= [object ["label" .= l, "count" .= n] | (l, n) <- siteAllowed s] | not (null (siteAllowed s))] )

instance FromJSON Expected where
  parseJSON = withObject "expected stop" $ \o -> do
    cores <- o .: "cores" :: Parser [Value]
    sites <- fmap concat $ forM cores $ withObject "expected core" $ \c -> do
      core <- c .: "core"
      rows <- c .: "sites" :: Parser [Value]
      forM rows $ withObject "expected site" $ \s -> do
        allowed <- fromMaybe [] <$> (s .:? "allowed" :: Parser (Maybe [Value]))
        pairs <- forM allowed $ withObject "allowed count" $ \a -> (,) <$> a .: "label" <*> a .: "count"
        ExpectedSite core <$> s .: "site" <*> s .: "exceptions" <*> s .: "count" <*> pure pairs
    heap <- o .:? "heap_break" >>= traverse hexValue
    rejected <- fromMaybe 0 <$> o .:? "rejected"
    labelRows <- fromMaybe [] <$> (o .:? "labels" :: Parser (Maybe [Value]))
    labels <- forM labelRows $ withObject "label" $ \l -> (,) <$> l .: "label" <*> (l .:? "heap_break" >>= traverse hexValue)
    Expected <$> o .: "route" <*> o .: "stop" <*> pure sites <*> pure heap <*> pure rejected <*> pure labels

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
      pure (Fired (ExpectedSite core site exceptions (fromMaybe held count) []) records name)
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

-- | The expected set of route `route`, stop `stop`, from a decoded emulator capture: the sites
-- that fired and the heap break, both as of its latest stop, and no rejected calls.
expectFrom :: String -> String -> Value -> Either String Expected
expectFrom route stop decoded = do
  (fired, _) <- firedSites decoded
  (_, heap, _) <- heapBreaks decoded
  pure (Expected route stop (sortOn siteKey (map firedSite fired)) heap 0 [])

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
-- the same route and stop, replacing that label's earlier counts; an unlabelled entry there is
-- replaced. Each site of the result allows its count under every label, 0 where that input's
-- capture did not fire it; its count is the largest; the heap break is the highest of the inputs'.
mergeLabelled :: String -> Expected -> [Expected] -> [Expected]
mergeLabelled label entry entries = [e | e <- entries, not (same e)] ++ [combined]
  where
    same e = (expectedRoute e, expectedStop e) == (expectedRoute entry, expectedStop entry)
    kept = [e | e <- entries, same e, not (null (expectedLabels e))]
    priorLabels = [(l, b) | e <- kept, (l, b) <- expectedLabels e, l /= label]
    labels = priorLabels ++ [(label, expectedHeapBreak entry)]
    counts = [((siteKey s, l), n) | e <- kept, s <- expectedSites e, (l, n) <- siteAllowed s, l /= label]
      ++ [((siteKey s, label), siteCount s) | s <- expectedSites entry]
    keys = sort (nub (map (fst . fst) counts))
    sites = [ ExpectedSite core name exceptions (maximum (map snd allowed)) allowed
            | k@(core, name, exceptions) <- keys, let allowed = [(l, fromMaybe 0 (lookup (k, l) counts)) | (l, _) <- labels] ]
    heaps = mapMaybe snd labels
    combined = entry { expectedSites = sites, expectedHeapBreak = if null heaps then Nothing else Just (maximum heaps), expectedLabels = labels }

-- | The entry for stop `stop`, and route `route` when given; refuses none or several.
selectExpected :: String -> Maybe String -> [Expected] -> Either String Expected
selectExpected stop route entries = case [e | e <- entries, expectedStop e == stop, maybe True (== expectedRoute e) route] of
  [e] -> Right e
  [] -> Left ("the expected file has no stop " ++ stop ++ maybe "" (" on route " ++) route)
  _ -> Left ("the expected file has stop " ++ stop ++ " on several routes; name one with --route")

-- | `checkMatches`: for each expected site whose allowed counts differ between scenario inputs, its
-- line ("<site> N: matches <label>") and record.
data GuardCheck = GuardCheck { checkUnexpected, checkOver, checkQuiet :: [Value], checkMatches :: [(String, Value)] }

guardUnexpected :: GuardCheck -> Bool
guardUnexpected = not . null . checkUnexpected

-- | Compares the sites that fired in a decoded capture with the expected set, and each core's
-- rejected calls at every stop with the expected count. A count up to the largest allowed is in
-- the set; where the scenario inputs allow different counts, the count is matched to the labels
-- whose count it equals.
checkGuards :: Expected -> Value -> Either String GuardCheck
checkGuards expected decoded = do
  (fired, dropped) <- firedSites decoded
  rejected <- rejectedCalls decoded
  let key = siteKey
      expectedCount s = lookup (key s) [(key e, siteCount e) | e <- expectedSites expected]
      siteFields s = ["core" .= siteCore s, "site" .= siteName s, "exceptions" .= siteExceptions s]
      over' = [(k, core, n) | (k, core, n) <- rejected, n > expectedRejected expected]
      unexpected =
        [ object (("what" .= ("site" :: String)) : siteFields s ++ ["count" .= siteCount s, "records" .= firedRecords f])
        | f <- fired, let s = firedSite f, expectedCount s == Nothing ]
        ++ [ object ["what" .= ("refusal-area-full" :: String), "core" .= core, "dropped" .= n] | (core, n) <- dropped, n > 0 ]
        ++ [ object ["what" .= ("rejected" :: String), "core" .= core, "count" .= maximum counts, "expected" .= expectedRejected expected, "first_stop" .= minimum stops]
           | core <- nub [core | (_, core, _) <- over'], let stops = [k | (k, c, _) <- over', c == core], let counts = [n | (_, c, n) <- over', c == core] ]
      over = [ object (siteFields s ++ ["count" .= siteCount s, "expected_count" .= n])
             | f <- fired, let s = firedSite f, Just n <- [expectedCount s], siteCount s > n ]
      quiet = [object (siteFields e ++ ["expected_count" .= siteCount e]) | e <- expectedSites expected, key e `notElem` map (key . firedSite) fired]
      matches =
        [ ( described ++ " " ++ show count ++ ": "
              ++ (if null labels
                    then "matches no scenario input (allowed " ++ intercalate ", " [show n ++ " " ++ l | (l, n) <- siteAllowed e] ++ ")"
                    else "matches " ++ intercalate " and " labels)
          , object (siteFields e ++ ["count" .= count, "allowed" .= [object ["label" .= l, "count" .= n] | (l, n) <- siteAllowed e], "matches" .= labels]) )
        | e <- expectedSites expected, length (nub (map snd (siteAllowed e))) > 1
        , let found = [f | f <- fired, key (firedSite f) == key e]
              count = maybe 0 (siteCount . firedSite) (listToMaybe found)
              labels = [l | (l, n) <- siteAllowed e, n == count]
              described = case listToMaybe found >>= firedName of
                Just name -> name ++ " (site " ++ siteName e ++ ", core " ++ show (siteCore e) ++ ")"
                Nothing -> "site " ++ siteName e ++ " on core " ++ show (siteCore e) ]
  pure (GuardCheck unexpected over quiet matches)

-- | The decoded document with `expected_guards` and an UNEXPECTED alert per unexpected entry.
withGuardCheck :: FilePath -> Expected -> GuardCheck -> Value -> Value
withGuardCheck file expected check (Object o) = Object (KM.insert "expected_guards" report (KM.insert "alerts" alerts o))
  where
    report = object
      [ "file" .= file, "route" .= expectedRoute expected, "stop" .= expectedStop expected
      , "verdict" .= (if guardUnexpected check then "unexpected" else "clean" :: String)
      , "unexpected" .= checkUnexpected check, "over_expected" .= checkOver check, "expected_not_fired" .= checkQuiet check
      , "labels" .= map fst (expectedLabels expected), "scenario_matches" .= map snd (checkMatches check), "scenario_lines" .= map fst (checkMatches check)
      , "meaning" .= ("refusal sites that fired at this read against the emulator's set for this route and stop: a site outside it, a full refusal area, or a core whose trace rejected count (normal-operation calls dropped for out-of-range arguments) exceeds the expected count (0) at any stop is UNEXPECTED; over_expected sites are in the set but fired more often than any scenario input allows; counts are each site's counter, the exception count, or the records the area kept. Where the set merges scenario inputs (labels, e.g. charge done or not done) that allow a site different counts, scenario_matches names the inputs whose count the read's equals. The FIFO-control guard (0x0397) is optional at every stop with no count limit, so it is never listed here" :: String) ]
    existing = case KM.lookup "alerts" o of Just (Array a) -> V.toList a; _ -> []
    alerts = Array (V.fromList (existing ++ map (toJSON . alertText) (checkUnexpected check)))
    alertText v = case v of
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
