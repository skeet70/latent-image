{-# LANGUAGE OverloadedStrings #-}
-- | The table of 0.1's settings, `settings.json`: one row for each property a screen sets or a commit sets with it.
--
-- `field` is the property's place in the bank image at `0x96cc64`, `custom_record` says whether C's record holds it too,
-- and `default` is stock's stored default, null where stock takes it from the body's adjustment data. `codes` and `range`
-- are the stored codes 0.1 allows; `unsaved` are codes 0.1 offers and does not keep, `left_out` codes stock offers and
-- 0.1 does not. `menu` is the property whose
-- conversion table turns `row`, the word in the values array of the menu node `node`, into the code. `commit` is the
-- case of stock's commit `0xd4fc74` that sets it, null where a dial or an arrow does; `live` is the cell the commit
-- writes for the running camera. `kept` is false where stock resets the property at every start.
--
-- White balance `custom` is under `unsaved` because it is kept only with its gains: twelve bytes at `0x128` of the settings
-- image (`0xd1d368`), which are no property. `0x1c6` has no row; it is only a companion.
module SettingsTable
  ( Table (..), Setting (..), Field (..), Choice (..), Values (..), Companion (..)
  , parseTable, render, checkImage
  ) where

import Control.Monad (forM_, unless, when)
import Data.Aeson (FromJSON (..), Value (..), eitherDecodeStrict', withObject, withText, (.!=), (.:), (.:?))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser)
import Data.Bits (shiftL)
import qualified Data.ByteString as B
import Data.Char (isAsciiLower, isDigit, toUpper)
import Data.List (intercalate, nub, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (isNothing)
import qualified Data.Text as T
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.ModalRuntime.MenuTables (Address (..), ConversionRow (..), Image, PropertyId (..), Walk (..), conversionTable, imageWord)
import qualified Replacement.ModalRuntime.MenuTables as Menu (TableStatus (..))

newtype Hex = Hex Word32

instance FromJSON Hex where
  parseJSON = withText "a hexadecimal number" $ \text -> case T.unpack text of
    '0' : 'x' : digits | [(value, "")] <- readHex digits -> pure (Hex value)
    _ -> fail "not a hexadecimal number"

data Field = Field { fieldByte :: Word32, fieldLsb :: Word32, fieldBits :: Word32 } deriving (Eq, Show)

data Choice = Choice { choiceName :: String, choiceRow :: Maybe Word32, choiceCode :: Word32 } deriving (Eq, Show)

data Values = Listed [Choice] | Range Word32 Word32 deriving (Eq, Show)

data Companion = Companion { companionProperty :: Word32, companionWhen :: String } deriving (Eq, Show)

data Setting = Setting
  { settingName :: String
  , settingProperty :: Word32
  , settingField :: Field
  , settingCustomRecord :: Bool
  , settingDefault :: Maybe Word32
  , settingKept :: Bool
  , settingMenu :: Maybe (Word32, Word32)
  , settingCommit :: Maybe Word32
  , settingValues :: Values
  , settingUnsaved :: [Choice]
  , settingLeftOut :: [Choice]
  , settingScreen :: Maybe String
  , settingCompanions :: [Companion]
  } deriving (Eq, Show)

newtype Table = Table { tableSettings :: [Setting] } deriving (Eq, Show)

instance FromJSON Field where
  parseJSON = withObject "field" $ \o -> Field <$> o .: "byte" <*> o .: "lsb" <*> o .: "bits"

instance FromJSON Companion where
  parseJSON = withObject "companion" $ \o -> do
    Hex property <- o .: "property"
    Companion property <$> o .: "when"

choices :: Value -> Parser [Choice]
choices = withObject "codes" $ \o -> mapM choice (KM.toList o)
  where choice (name, value) = withObject "code" (\c -> Choice (K.toString name) <$> c .:? "row" <*> c .: "code") value

instance FromJSON Setting where
  parseJSON = withObject "setting" $ \o -> do
    Hex property <- o .: "property"
    menu <- o .:? "menu"
    node <- o .:? "node"
    commit <- o .:? "commit"
    listed <- mapM choices =<< o .:? "codes"
    range <- o .:? "range"
    values <- case (listed, range) of
      (Just codes, Nothing) -> pure (Listed (sortOn choiceCode codes))
      (Nothing, Just r) -> Range <$> r .: "first" <*> r .: "last"
      _ -> fail "a setting has either codes or a range"
    Setting <$> o .: "name" <*> pure property <*> o .: "field" <*> o .: "custom_record" <*> o .: "default"
      <*> o .:? "kept" .!= True
      <*> pure (do { Hex m <- menu; Hex n <- node; pure (m, n) })
      <*> pure (do { Hex c <- commit; pure c })
      <*> pure values <*> (maybe (pure []) choices =<< o .:? "unsaved") <*> (maybe (pure []) choices =<< o .:? "left_out") <*> o .: "screen" <*> o .: "companions"

instance FromJSON Table where
  parseJSON = withObject "settings table" $ \o -> do
    schema <- o .: "schema"
    unless (schema == (1 :: Int)) (fail "the settings table's schema is not 1")
    Table <$> o .: "settings"

parseTable :: B.ByteString -> Either String Table
parseTable bytes = do
  table@(Table settings) <- eitherDecodeStrict' bytes
  let properties = map settingProperty settings
      known property = property `elem` properties || property `elem` notKept
  unless (properties == nub (sortOn id properties)) (Left "properties do not rise")
  unless (length settings == length (nub (map settingName settings))) (Left "names repeat")
  forM_ settings $ \s -> do
    let bad reason = Left (settingName s ++ ": " ++ reason)
        fits code = code < 1 `shiftL` fromIntegral (fieldBits (settingField s))
        allowed code = case settingValues s of
          Listed codes -> code `elem` map choiceCode codes
          Range first end -> code >= first && code <= end
        named = case settingValues s of { Listed codes -> codes; Range _ _ -> [] } ++ settingUnsaved s ++ settingLeftOut s
    unless (identifier (settingName s) && all (identifier . choiceName) named) (bad "a name is not lower-case with underscores")
    case settingValues s of
      Range first end -> unless (first <= end && fits end) (bad "the range does not fit the field")
      Listed codes -> unless (not (null codes) && all (fits . choiceCode) codes) (bad "a code does not fit the field")
    unless (length (nub (map choiceCode named)) == length named) (bad "a code has two names")
    unless (maybe True allowed (settingDefault s)) (bad "stock's default is not allowed")
    unless (all (known . companionProperty) (settingCompanions s)) (bad "a companion has no row")
    when (isNothing (settingScreen s) && settingProperty s `notElem` concatMap (map companionProperty . settingCompanions) settings)
      (bad "neither a screen nor another setting sets it")
  pure table
  where
    identifier name = case name of
      first : _ -> isAsciiLower first && all (\c -> isAsciiLower c || isDigit c || c == '_') name
      [] -> False
    -- Program shift lies in the part of the bank that is not stored.
    notKept = [0x1c6]

-- | The differences between the table and stock's bytes: every code against its conversion row and menu node, and every
-- field and default against the settings manifest of image 4.
checkImage :: Image -> Value -> Table -> [String]
checkImage image manifest (Table settings) = concatMap check settings
  where
    records = case manifest of
      Object o | Just (Array items) <- KM.lookup "properties" o ->
        M.fromList [(property, item) | item@(Object p) <- foldr (:) [] items, Just property <- [number =<< KM.lookup "property" p]]
      _ -> M.empty
    check s = map ((settingName s ++ ": ") ++) (codes s ++ storage s)
    codes s = case settingMenu s of
      Nothing -> []
      Just (menu, node) -> case conversionTable image (PropertyId menu) of
        Menu.Table _ (Walked rows) ->
          let offered = nodeRows node
              one choice = case choiceRow choice of
                Nothing -> [choiceName choice ++ " has no row"]
                Just row
                  | fmap conversionStored (at rows row) /= Just (choiceCode choice) -> [choiceName choice ++ " is not the code of row " ++ show row]
                  | otherwise -> []
              listed = case settingValues s of { Listed cs -> cs; Range _ _ -> [] }
              named = listed ++ settingUnsaved s ++ settingLeftOut s
              missing = [row | row <- offered, Just code <- [conversionStored <$> at rows row], code `notElem` map choiceCode named]
          in concatMap one named ++ ["the menu offers row " ++ show row ++ ", which the table does not name" | row <- missing, not (null offered)]
        _ -> ["its menu property has no conversion table"]
    nodeRows node = case imageWord image (Address (node + 32)) of
      Just values | values /= 0 -> go values
      _ -> []
      where
        go at' = case (imageWord image (Address at'), imageWord image (Address (at' + 4))) of
          (Just 0x7ffffffe, Just 0) -> []
          (Just row, Just _) | row < 0x100 -> row : go (at' + 8)
          _ -> []
    at rows row = if fromIntegral row < length rows then Just (rows !! fromIntegral row) else Nothing
    storage s = case M.lookup (settingProperty s) records of
      Nothing -> ["the manifest has no such property"]
      Just record ->
        let live = nub [f | (slot, False, Right f) <- arms record, slot /= Just False]
            stock = nub [c | (slot, True, Left c) <- arms record, slot /= Just False]
            custom = or [True | (Just False, False, _) <- arms record]
        in ["field is " ++ show live | live /= [settingField s]]
          ++ ["default is " ++ show stock | stock /= maybe [] pure (settingDefault s)]
          ++ ["custom_record is wrong" | custom /= settingCustomRecord s]

-- | A getter's paths: whether it is for the ordinary slot, whether for the default, and the constant or field it returns.
arms :: Value -> [(Maybe Bool, Bool, Either Word32 Field)]
arms record = [arm | path <- maybe [] list (look ["getter", "paths"] record), Just arm <- [armOf path]]
  where
    armOf path = do
      result <- look ["end", "result"] path
      let guards = maybe [] list (look ["guards"] path)
          decided argument = [equal == holds | g <- guards, (look ["subject", "argument"] g >>= number) == Just argument
            , Just (String condition) <- [look ["condition"] g], Just (Bool holds) <- [look ["holds"] g]
            , (look ["constant"] g >>= number) == Just 1, let equal = condition == "eq"]
          ordinary = case decided 3 of { [] -> Nothing; answers -> Just (or answers) }
          isDefault = or (decided 2)
      kind <- look ["kind"] result
      value <- case kind of
        String "constant" -> Left <$> (look ["value"] result >>= number)
        String "field" -> Right <$> (Field <$> (look ["location", "offset"] result >>= number) <*> (look ["extract", "lsb"] result >>= number)
          <*> (look ["extract", "bits"] result >>= number))
        _ -> Nothing
      pure (ordinary, isDefault, value)
    list value = case value of { Array items -> foldr (:) [] items; _ -> [] }

look :: [T.Text] -> Value -> Maybe Value
look [] value = Just value
look (key : rest) (Object o) = look rest =<< KM.lookup (K.fromText key) o
look _ _ = Nothing

number :: Value -> Maybe Word32
number value = case value of
  Number n -> Just (truncate n)
  String text | '0' : 'x' : digits <- T.unpack text, [(n, "")] <- readHex digits -> Just n
  _ -> Nothing

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

-- | The rows as Rust: a module for each setting and the table itself, by rising property number.
render :: Table -> String
render (Table settings) = unlines (concatMap setting settings ++ ["pub static SETTINGS: Table<" ++ show (length settings) ++ "> = Table::new(["]
    ++ ["    " ++ settingName s ++ "::SETTING," | s <- settings] ++ ["]);"])
  where
    setting s =
      [ "pub mod " ++ settingName s ++ " {"
      , "    use super::*;"
      , "    pub const ID: PropertyId = PropertyId(" ++ hex (settingProperty s) ++ ");" ]
      ++ named s ++ map constant (settingUnsaved s)
      ++ [ "    pub const SETTING: Setting = Setting {"
         , "        id: ID,"
         , "        codes: " ++ codes s ++ ","
         , "        default: " ++ maybe "None" (\code -> "Some(StoredCode(" ++ show code ++ "))") (settingDefault s) ++ ","
         , "        in_custom_record: " ++ bool (settingCustomRecord s) ++ ","
         , "        kept: " ++ bool (settingKept s) ++ ","
         , "        commit: " ++ maybe "None" (\c -> "Some(PropertyId(" ++ hex c ++ "))") (settingCommit s) ++ ","
         , "        companions: &[" ++ intercalate ", " ["PropertyId(" ++ hex (companionProperty c) ++ ")" | c <- settingCompanions s] ++ "],"
         , "    };"
         , "}" ]
    named s = case settingValues s of
      Listed cs -> map constant cs
      Range first end -> ["    pub const FIRST: StoredCode = StoredCode(" ++ show first ++ ");", "    pub const LAST: StoredCode = StoredCode(" ++ show end ++ ");"]
    constant c = "    pub const " ++ map toUpper (choiceName c) ++ ": StoredCode = StoredCode(" ++ show (choiceCode c) ++ ");"
    codes s = case settingValues s of
      Listed cs -> "Codes::Listed(&[" ++ intercalate ", " [map toUpper (choiceName c) | c <- cs] ++ "])"
      Range _ _ -> "Codes::Range(FIRST, LAST)"
    bool value = if value then "true" else "false"
