//! 极简 XML 解析：只够读 WebDAV 的 `multistatus`（元素名、子元素、直接文本与实体解码）。

/// 解析出来的一个元素。
#[derive(Debug, Clone)]
pub struct Node {
    /// 原始元素名（带命名空间前缀）。
    pub name: String,

    /// 去掉前缀后的本地名。
    pub local_name: String,

    /// 直接文本内容（含实体解码后的字符）。
    pub text: String,

    /// 子元素。
    pub children: Vec<Node>,
}

impl Node {
    /// 第一个名字匹配的子元素（本地名大小写不敏感）。
    pub fn child(&self, local_name: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|child| child.local_name.eq_ignore_ascii_case(local_name))
    }

    /// 所有名字匹配的子元素。
    pub fn children_named(&self, local_name: &str) -> Vec<&Node> {
        self.children
            .iter()
            .filter(|child| child.local_name.eq_ignore_ascii_case(local_name))
            .collect()
    }

    /// 第一个匹配子元素的直接文本。
    pub fn child_text(&self, local_name: &str) -> Option<String> {
        self.child(local_name).map(|child| child.text.clone())
    }
}

/// 解析 XML 文本，返回根元素。
pub fn parse(source: &str) -> Result<Node, String> {
    let source = source.trim_start_matches('\u{feff}');
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut stack: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;
    while index < bytes.len() {
        if bytes[index] == b'<' {
            if source[index..].starts_with("<!--") {
                let end = source[index + 4..]
                    .find("-->")
                    .ok_or_else(|| "XML 注释没有结束".to_owned())?;
                index += 4 + end + 3;
                continue;
            }
            if source[index..].starts_with("<![CDATA[") {
                let end = source[index + 9..]
                    .find("]]>")
                    .ok_or_else(|| "CDATA 没有结束".to_owned())?;
                let text = &source[index + 9..index + 9 + end];
                if let Some(parent) = stack.last_mut() {
                    parent.text.push_str(text);
                }
                index += 9 + end + 3;
                continue;
            }
            if source[index..].starts_with("<?") || source[index..].starts_with("<!") {
                let end = source[index..]
                    .find('>')
                    .ok_or_else(|| "XML 声明没有结束".to_owned())?;
                index += end + 1;
                continue;
            }
            let close = source[index..]
                .find('>')
                .ok_or_else(|| "XML 标签没有结束".to_owned())?;
            let inside = source[index + 1..index + close].trim();
            if let Some(name) = inside.strip_prefix('/') {
                let name = name.trim();
                let node = stack
                    .pop()
                    .ok_or_else(|| format!("多余的结束标签 </{name}>"))?;
                if !node.name.eq_ignore_ascii_case(name)
                    && !node.local_name.eq_ignore_ascii_case(name)
                {
                    return Err(format!("结束标签 </{name}> 对不上开始标签 <{}>", node.name));
                }
                attach(node, &mut stack, &mut root)?;
            } else {
                let self_closing = inside.ends_with('/');
                let inside = inside.trim_end_matches('/').trim();
                let name = inside
                    .split(|ch: char| ch.is_whitespace())
                    .next()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| "XML 标签缺少名字".to_owned())?
                    .to_owned();
                let local_name = name.rsplit(':').next().unwrap_or(&name).to_owned();
                let node = Node {
                    name,
                    local_name,
                    text: String::new(),
                    children: Vec::new(),
                };
                if self_closing {
                    attach(node, &mut stack, &mut root)?;
                } else {
                    stack.push(node);
                }
            }
            index += close + 1;
        } else {
            let end = source[index..]
                .find('<')
                .map(|offset| index + offset)
                .unwrap_or(bytes.len());
            let text = decode_entities(&source[index..end]);
            if let Some(parent) = stack.last_mut() {
                parent.text.push_str(&text);
            }
            index = end;
        }
    }
    if !stack.is_empty() {
        return Err(format!(
            "XML 标签 <{}> 没有结束",
            stack.last().map(|node| node.name.as_str()).unwrap_or("")
        ));
    }
    root.ok_or_else(|| "XML 没有根元素".to_owned())
}

fn attach(node: Node, stack: &mut [Node], root: &mut Option<Node>) -> Result<(), String> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err("XML 有多个根元素".to_owned());
    }
    Ok(())
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let Some(end) = rest.find(';') else {
            out.push('&');
            continue;
        };
        let entity = &rest[..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
        } else {
            out.push('&');
            out.push_str(entity);
            out.push(';');
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multistatus_with_namespaces_and_entities() {
        let xml = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/dav/%E4%B8%AD/a%20b.zip</D:href>
    <D:propstat>
      <D:prop>
        <D:getetag>&quot;abc&quot;</D:getetag>
        <D:getcontentlength>123</D:getcontentlength>
        <D:resourcetype/>
      </D:prop>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
</D:multistatus>"#;
        let root = parse(xml).unwrap();
        assert_eq!(root.local_name, "multistatus");
        let responses = root.children_named("response");
        assert_eq!(responses.len(), 1);
        assert_eq!(
            responses[0].child_text("href").unwrap(),
            "/dav/%E4%B8%AD/a%20b.zip"
        );
        let propstat = responses[0].child("propstat").unwrap();
        let prop = propstat.child("prop").unwrap();
        assert_eq!(prop.child_text("getetag").unwrap(), "\"abc\"");
        assert!(prop.child("resourcetype").unwrap().children.is_empty());
    }
}
